// ---------- ⓘ help ----------
// A short, plain explanation for each card and settings section, opened
// from an ⓘ beside its heading. addHelp() finds the headings by their
// text after each page is drawn, so a page needs no change to get one.
// Text between ** ** is bold, between ` ` is code. Keep each to what it is, what the choices
// do and when to use them.

const HELP = {
  "What's wrong?": [
    "Type what's wrong in your own words (\"no sound\", \"printr offline\": typos are fine), press a problem, or click the part of the PC picture that's playing up. Forge runs the read-only checks for that problem side by side, each with a time limit, and shows what each found: **Problem**, **Worth a look**, **Fine** or **Couldn't check**.",
    "The first problem found is the **likely cause**. A check that failed, ran out of time or printed too much says **Couldn't check** and why: Forge never counts that as fine. **Raw output** shows what Windows printed.",
    "When your words match none of Forge's problems, a model on this PC picks the closest one (it only picks: the checks are Forge's own). The dot on each part of the picture is its last result.",
    "Tasks get the same checks as the **pc_check** tool, so a task asked to troubleshoot uses them instead of writing its own PowerShell. A task can't run a fix: it tells you which one to press here.",
  ],
  "Explain a code": [
    "Paste one code or a whole error message. Forge knows the common Windows, Windows Update, crash, installer, Device Manager and blue screen codes, with what usually helps. For any other Windows code it asks this PC's own message table. A code says what Windows reported, not why: treat it as a lead, not a verdict.",
    "Tasks have the same list as the **explain_code** tool, and a command's result names what a crash or installer exit code means.",
  ],
  "Fixes Forge ran": [
    "Every fix you pressed, here and on Overview. Each runs the same way: Forge **checks again just before** and doesn't run it if the problem is gone or changed, **notes it down**, runs it **once**, then **reads the result back** from Windows.",
    "**Fixed**: checked again and it reads fine. **Didn't change**: it ran but Windows still shows the problem (some need a restart); Forge won't run it again by itself. **Didn't work**: the command failed or Windows didn't get your OK. **Not run**: things had changed. **Not sure**: Forge couldn't check afterwards, or it stopped while the fix ran.",
    "A **Not sure** fix is held back until you look and press **Clear**, since it may have half run. One fix runs at a time.",
  ],
  "KillerBench's checks for tasks": [
    "KillerBench is a free, open-source (GPLv3) Windows diagnose-and-repair app. Its **KillerMCP** is a local MCP server that gives AI tools its read-only check areas. Forge doesn't include or run it: install both yourself, then **Add to Forge** puts KillerMCP in forge.toml (a copy of the old file is kept) and tasks get its tools after Forge restarts.",
    "Its repairs stay off unless you turn them on in KillerBench's own settings, and Forge asks you before each call it makes.",
  ],
  "Snip and ask": [
    "The pictures here go with the ask: a snip (**Ctrl+Alt+S** with the tray icon running), one you paste, or one you pick with **🖼 Picture**. Up to six.",
    "**Mark it up** opens one large. Draw round what you mean, or press on a spot, and write a note for each number. The model gets the circles on the picture and your notes as text; one that can't see gets the notes and the text Forge reads in the picture.",
    "Pictures and marks are kept on this PC, and go only where the task's model runs.",
  ],
  "Worth remembering?": [
    "After a task you asked for, a model on this PC reads what you wrote and what the task's tools showed, and suggests up to three facts that would help later work: how you like things done, or something true of the project. It runs while the PC is quiet and never uses a cloud model.",
    "Each one shows the words it rests on. **Keep** saves it to Memory, **Change…** lets you put it in your own words first, and **No** drops it for good: Forge won't suggest it again. A line crossed out above it is the older fact it would replace.",
    "Nothing is remembered until you press Keep. The same suggestions wait under Library › Memory. Turn this off in Settings › Feedback loop.",
  ],
  "What Forge looked at itself": [
    "When a model says it is done, Forge looks for itself rather than take its word. **Quotations** of six words or more are looked for in what the task read. **Links** count as opened only when the task went to that page. A **web page** the task built is opened on a phone's and a desktop's width, light and dark, and its errors are read. A **document** is read back from its file, and a model that sees only your request and the file says what is missing.",
    "Anything wrong goes back to the model first, so what you see here is what is left. A page that doesn't open or work, or a document that can't be read, hands the task back once.",
    "Turn any of these off in Settings › Feedback loop.",
  ],
  "Checks and the reviewer's points": [
    "Forge doesn't take a passing or failing check at its word. A check that **fails** is run again on its own up to 3 times before the work goes back. Passing every time means a busy PC or a flaky test, not a broken step, so it counts as passed and is listed under Settings › Feedback loop › Flaky checks. Failing again means the failure is real.",
    "When a step **changes its tests or the check** (pytest.ini, ruff.toml, the guardrails kit…), Forge also runs the check with those files as they were before the step, on the new code, and counts the tests in the files it changed. Fewer tests (a skipped one counts as gone), or old tests that fail, hand the work back once; if it happens again you see it here instead. Sometimes the ask really means a test should change: then the answer should say which and why.",
    "When the reviewer hands work back, each of its points gets a **number**. The next try must answer each one: fixed, rejected with a reason, or later. A point it skips, a rejection with no reason, or \"fixed\" from a coding step that changed no files counts as still open. The reviewer reads the answers with the new work.",
    "Turn each of these off in Settings › Feedback loop.",
  ],
  "Flaky checks": [
    "Checks that failed and then passed 3 times in a row when Forge ran them again on their own. The work counted as done, but a test that does this often is worth fixing: it can hide a real failure one day. Press **Fixed** to take one off the list.",
  ],
  "Helpers": [
    "Tasks get a tool, **look_into**: they hand a question to a helper with a fresh, empty context window. The helper can only read (files, searches, web pages, docs, memory), and each thing it does goes through the task's own permissions; anything that would need your OK is skipped and noted. It gives back a short report with where each fact came from.",
    "This keeps the task's own window for the work instead of pages of search results, which matters most for small local models. On a task's page, **How the helper looked** under the step shows its model, calls, time and tokens; its tokens count to the task.",
    "Leave a kind of work on **The task's own model** to share the loaded model, or pick a small fast model, or one on your other PC so the helper runs alongside. Cloud models are never used as helpers.",
  ],
  // Settings › Other AI tools
  "Other AI tools": [
    "**Connect** adds Forge to a tool's list of MCP servers, so it can hand Forge jobs for your local models (`forge_run`), run your saved tools and read your house rules. Forge copies the tool's settings file to its data folder (connect-backups) first, and **Disconnect** takes out only what Forge added.",
    "For Claude Code, Connect can also add hooks: when you send a prompt it reports **working**, when it stops to ask you **waiting**, and when it finishes **done**. A waiting tool shows on Home under Needs you, rings the chime and lights the tray dot.",
    "The hooks also say each step it takes (**Editing main.rs**, **Running cargo test**) and how many helpers (subagents) it has at work, and when you close Claude Code it leaves the list at once. One that says nothing for 20 minutes while working shows as **no word**, since it may have been closed without saying so, and goes after 3 hours. Hooks from an older Forge show **Update reporting in**.",
    "Any script can report too: `forge outside waiting --tool \"Backup\" --note \"Plug in the drive\"`, then `forge outside done --tool \"Backup\"`.",
  ],
  "What they said lately": [
    "Each outside tool's last word: waiting first, then working, then done. Done goes after two hours, and a tool not heard from for twelve hours is taken off. **Clear** takes one off now. The list starts empty after Forge restarts.",
  ],
  // This PC › Controls and the quick panel (1.7.0)
  "Controls": [
    "Every lever for the PC on one page: holding Forge back, sharing the graphics card, Game time, Forge's limits and the checks you can run. Nothing moved away: each one still works where it was too, and the small grey line says where.",
    "The ones you reach for most are also in the **quick panel**: click the meters at the bottom of the sidebar, pick **PC controls** in the tray's menu, or press **Ctrl+K** and type what you want, such as `pause` or `hold`.",
  ],
  "Hold Forge back": [
    "**Pause everything** stops it all for a while: running tasks pause, nothing new starts, the apps Forge looks after wait and the graphics card is freed. **New tasks** off holds only new work: what is running carries on. **Quiet hours** are times nothing new starts by itself, set under Schedules.",
  ],
  "Sharing the graphics card": [
    "Who is using the graphics card now, and the rules Forge follows to share it: the order apps go in, the programs it always steps aside for, and the apps it pauses while a game or render keeps the card busy. **Edit order**, **Edit list** and **Change** open the full page for each.",
  ],
  "Games and limits": [
    "**Game time** holds Forge's tasks and the apps it looks after while a game runs, and can also unload models, pause OneDrive and pause GPU containers (choose those under This PC › Games). **Forge's limits** are the lines it keeps to before starting a task; they live in forge.toml under [limits].",
  ],
  "Checks you can run": [
    "Checks that otherwise run by themselves: the **PC checkup** every 6 hours, the **speed test** every few days and **drive checks** daily once you allow them. Run one now when you have changed something and want to see the effect.",
  ],
  "This PC right now": [
    "The quick panel: live numbers for the graphics card, CPU and RAM, who has the graphics card, Pause everything, New tasks and Game time. Close it with Esc or a click outside. **All controls** opens This PC › Controls.",
  ],
  "Who has the graphics card": [
    "Forge's own tasks and each app Forge looks after, with what each is doing: working, waiting its turn, paused for you or free to run. The reasons are under This PC › GPU sharing › Right now.",
  ],
  // Settings › Forge health
  "What you use": [
    "What you open and press in this window, counted on this PC only so the layout can be reviewed on real use: pages opened and rough time on each (time stops two minutes after your last key, click or scroll), cards that came into view, buttons and switches pressed, and Ctrl+K picks and searches that found nothing.",
    "Each is counted with where it came from: the window, Home, the quick panel, the mini view, Ctrl+K or the tray. Numbers in names are left out, so task numbers and times are not kept, and nothing is sent anywhere. Counts older than a year are removed.",
    "**Copy for a review** puts a plain-text summary on the clipboard to paste into a chat when the layout is next looked at.",
  ],
  // This PC › GPU sharing
  "GPU sharing": [
    "One place for every decision about who may use the graphics card. Forge looks every 2 seconds: it steps its own tasks aside for you and for apps that go first, and asks apps that can wait (they keep a **gpu-state.json** and read a **gpu-pause.json**) to pause.",
  ],
  "Right now": [
    "What each party is doing this moment: you, Forge's tasks and each app Forge looks after. **Why** opens every check Forge makes, the reading now against its limit; a **yes** is a check that is met. One met check is enough, once it has kept up long enough.",
  ],
  "Who goes first": [
    "One order you set, top first. **You** always come first: a game, a render or a program on your step-aside list pauses every app that can be asked to wait, and Forge's tasks step aside.",
    "Move **Forge's tasks** and each app up or down. Forge's tasks step aside for apps above them; apps below them finish the step they are on, then wait while Forge's tasks run. When two apps are at work at once, the lower one finishes its step and waits until the higher one has been idle for a minute.",
    "Nobody waits longer than the most you set under Sharing limits in one go: then it gets a turn with nobody holding it. **Let it run now** gives a waiting app its turn at once. **Never pause it** keeps an app running whatever happens.",
  ],
  "Block-out times": [
    "Set times of the week when the apps you pick, **Forge's tasks**, or both keep off the graphics card, such as weekday evenings. Times are this PC's clock. An end earlier than the start runs past midnight, and the same start and end means the whole day.",
    "While one is on, its apps are paused through their gpu-pause.json, as for a game (even ones set to Never pause), and carry on by themselves when it ends. Forge's tasks finish the step they are on and wait, and no new task starts on this PC; tasks for your other PC or the cloud go on. **Turn off** keeps one without it doing anything.",
  ],
  "Fair go": [
    "Over the last 7 days, for each one in your order: time on the GPU, time spent waiting for Forge or an app higher up, the longest single wait, and time paused for you. For Forge's tasks, waiting is time spent stepping aside.",
    "If something low in the order waits a lot and gets little GPU time, move it up, or lower the longest wait under Sharing limits.",
  ],
  "Decisions": [
    "Every time Forge stepped aside, paused an app or held one for its own tasks, with why and for how long. **Not paused** is heavy GPU use that stopped before it had kept up long enough: proof that short spikes are left alone. Point at the timeline for details.",
  ],
  "Worth a look": [
    "What the last 7 days of decisions say about the limits: time lost to everyday VRAM use, lots of short stretches, an app Forge kept waiting for. A button makes the suggested change; you can always change it back under Sharing limits.",
  ],
  "Sharing limits": [
    "The limits behind each decision. They start as forge.toml's ([limits] and [ai_use.pause]); a change here is kept on this PC and takes effect at the next reading. **Back to forge.toml's values** undoes every change made here.",
  ],
  // Projects
  "Project summary": [
    "A short living page for this project: **Key facts** (how it runs, where things are, what it is for), **What's been learned** and **Open questions**. A local model rewrites it after work in the project finishes, when the folder's git history or its docs packs change, and only while the PC is quiet. Every task in the project reads it first, before memory facts and past tasks.",
    "**Edit** to write it yourself: tasks read your version straight away, and Forge keeps your lines when it next updates it. **Update now** rewrites it at once. **Group** is where the project sits on the Tasks page; Forge picks one when it first writes the summary if you haven't. Turn summaries off in the project's settings.",
  ],
  "Bin": [
    "Tasks you put in the bin: from the Tasks list (tick or Ctrl+click several, then **Del** or **Bin**) or a task's own **Bin** button. They leave every list and the queue. **Ctrl+Z** on the Tasks list brings back the last ones you binned; **Bring back** works any time in the 30 days.",
    "After 30 days a task is deleted for good: its conversation, runs and notes. Files it made stay where they are. A running task, an epic's step or part of a bigger task can't be binned: cancel it, or bin the whole.",
  ],
  "Old chats": [
    "Chats from other chat apps, brought into Forge: Open WebUI running in Docker on this PC (Forge copies its chat database out, reads it and deletes the copy), or a file: ChatGPT's or Claude's export zip, an Open WebUI chat export or its webui.db. A chat brought in twice is kept once.",
    "Each chat goes in the project it is about when Forge is sure, otherwise **Not sorted yet**; move it with its project list. Tasks in that project can read the two old chats closest to their ask (shown as **Old chat** in their sources). **Suggest facts** has a local model read one chat and suggest up to 5 facts, which wait in Memory for your OK. Nothing leaves this PC, and cloud models never see old chats.",
  ],
  // Code page
  "Notes in this file": [
    "Notes you left on lines of this file. Select a line, press **Ctrl+K**, write the note and press **Note**: it shows under the line and moves with it as you edit, and Forge finds the line again if a task or another program changes the file.",
    "Your Ctrl+K asks about lines near a note are given the note, and so is every task in the project. **Fix my notes** starts one task that works through every note no task is on yet; its changes come back for you to review. Press **Done** on a note when you're finished with it.",
  ],
  "Asks about this file": [
    "Your Ctrl+K asks about this file, newest first: what you asked, the model, its answer and code, and whether you **kept** or **undid** the change, or made a task from it. Kept for 90 days.",
  ],
  "Project notes": [
    "The Key facts from the project's summary, which tasks in the project read first. Open the whole summary to edit it or have Forge update it now.",
  ],
  "Not sorted yet": [
    "Asks Forge couldn't place in a project when you asked them. Beside each is where Forge would put it now; **Move the N Forge is sure of** moves the clear ones in one go. Each task you move teaches the guess under the ask box.",
  ],
  "Web search": [
    "**Search with** picks where every task's web searches go. **Brave** uses your key and finds the most; past the daily paid limit (Settings › Forge health › Web searches) Forge searches free instead. **Browser on this PC** searches DuckDuckGo in Forge's own signed-out browser: free, no key. **DuckDuckGo** asks DuckDuckGo directly: free, quickest, finds the least.",
    "This only chooses the search engine. Whether a task may use the web at all comes from its permissions: research can, chat can't. Asks that need the web (a link, \"look up\", the news) get research by themselves.",
  ],
  "Where it works": [
    "The folder each run of this schedule works in. A schedule made by a task keeps that task's folder (when it's one of yours, not one Forge made) and its role, so its runs can do what that task could, such as run your script. Give it a folder here, or clear it to use the project's folder (or a new folder each run when the project has none).",
    "**Commands:** whether runs may run commands comes from their permissions. With **ask**, a new kind of command waits for you on an approval card; press **Always allow** there once and later runs go ahead. Turning the web **On** below gives runs the research permissions, which have no commands.",
  ],
  "Can it use the web?": [
    "**On** gives each run of this schedule the research permissions: it can search and read web pages, and write notes in its own folder. **Off** gives it chat permissions: no web, it answers from what it is given and what Forge remembers.",
    "Until you pick, Forge guesses from what the schedule asks: news, headlines, links or \"look up\" mean On. Which search engine it uses is set in Settings › Tools inside tasks › Web search.",
  ],
  // This PC
  "Tool and feature use": [
    "Each of Forge's task tools: how often models called it, how many calls failed (the same error in one run counts once, so one stuck task doesn't paint a tool red), and how many runs were offered it. **Show** picks the last 7 days, the last 30 days, or only runs since this version, so faults already fixed drop out.",
    "**What Forge sees** gives the reason: **Some fail** is more than one call in five; **Mostly failing** is more than half. It shows the most common error with a task that hit it, when the last one was and in which version, and for tools that were offered but not used, the words or role that brought them in.",
    "**Offer** is your say per tool. **Auto** lets each task's words decide (lean tools). **Always offer** gives it to every task from the start. **Never offer** keeps it from tasks; the few every task needs (ask_human, hand_back and the like) can't be turned off.",
  ],
  "Names models made up": [
    "Models sometimes call tools by another tool kit's name: grep, glob, edit, bash. Forge runs the matching Forge tool instead (search_files, list_dir, replace_in_file, run_command) and tells the model the real name, so the call isn't wasted.",
  ],
  "Tools tasks wished for": [
    "When a task needs a tool it doesn't have, it can say so with request_tool. Each wish shows here with what it wanted and why, and the task it came from. It may need a setting turned on, a connection, or a new tool.",
  ],
  "Pin tools": [
    "Give every task in one project or schedule some tools from the start, whatever its words say: for example web_search and web_fetch for a morning news schedule, or git for a coding project. Type the tool names separated by commas. A pin also beats Never offer in that place. **Unpin** takes them off.",
  ],
  "Web searches": [
    "Every web search Forge makes, by day: **paid** ones sent to Brave with your key, **free** ones (DuckDuckGo or the browser on this PC), ones **answered from the cache** and ones **stopped by a budget**. Noticed's news searches count as paid.",
    "**The cache:** the same words (in any order, small words left out) within the cache time get the stored results, from any task, and no search is sent. Inside one question, a search sharing most of its words with an earlier one gets that one's results back, with a note to use different words for something new.",
    "**Why the limits:** on 8 Dec 2026 research pairs sent about 465 searches in a day, where 0 to 50 is usual. Each turn of a pair searched again, often for the same thing in other words, and one turn that never finished made 46. The limits stop that: a task or a question past its limit is told to work with what it found, and past the daily limit searches use the free search.",
  ],
  // Models
  "Bench": [
    "A fixed set of test tasks, each with its own pass check, run the same way again and again. It is the one number that says whether Forge, its prompts or your models are really getting better at your work.",
    "**The switch:** **On** lets the bench run by itself in the night hours while you are away: the nightly round, the model scout's trials, tuning trials, a second round for a close call and a weekly check-up of each promoted model. **Only when I press Run** stops all of that; Run bench now and Try now still work. **Off** stops the bench altogether. The line under it says what runs next. **Skip tonight** (in the tray and the Inbox) pauses it for one night.",
    "**Run bench now** runs every task; type a model next to it to try that model alone. Each model's newest round shows the bench's answer for it: see **Should you use it?**",
    "**Runs of each task:** one lucky run proves little, so rounds you start and model trials run each task several times (3 by default). A task passes when most of its runs pass. The nightly round runs each task once so it fits the night.",
    "**Locked:** while locked, the tasks can't change, so every round is comparable. New tasks wait to join the next **bench version**; rounds run on an older version are marked.",
    "**Your recent tasks** lists your own finished work that passed its check or that you scored 8 or more. **Add to bench** makes it a bench task, judged by the review model.",
    "**Lean tools** shows each step only the tools it needs (the rest are one `more_tools` call away). Turn it off and run the bench to compare.",
  ],
  "Should you use it?": [
    "The bench's plain answer for every model it ran on its own, compared with the newest round of your usual line-up (Forge choosing models as for real work) on the same bench version.",
    "**Yes**: ahead by at least one task in each of its last two rounds, or by at least two tasks in one round that ran each task 3 times. It names the kind of work it did best at; **Promote** makes Forge pick it first for that work. **No**: behind by as much, or its test didn't finish. **Not sure**: one close round, rounds that disagree, or rounds on an older bench version. While the bench is On, Forge runs a second round of a close call by itself and then answers.",
    "**Keep promoted** / **Undo?**: a promoted model gets a check-up round each week. Behind twice, and the answer turns to Undo? with a card in the Inbox. Forge never moves a model by itself.",
  ],
  "Picked first for each kind of work": [
    "The model promoted for each kind of work. Forge picks it first for that work while it fits the PC and isn't avoided; anything else is left to Forge's usual choice.",
    "Only one model is promoted for each kind of work: promoting another one replaces it, and the bench and the Inbox say which before you press. **Undo** keeps the model in use, Forge just stops picking it first. A model removed from the PC loses its promotion.",
  ],
  "Model scout": [
    "Once a month the scout reads Ollama's library for new models with tools that fit your GPU and fill gaps on the variety map. It picks up to two, downloads them at night and runs the bench on each.",
    "Each result shows how it did against your current models, with the bench's Yes, No or Not sure and **Keep** or **Remove**. Until you answer, a tried model stays On trial: only the bench uses it. Promoting it also keeps it. Nothing stays on your PC unless you press Keep or Promote. The scout only tries models while the bench is On; Try now works any time it isn't Off. **Add a model to try** puts one you name (for example an hf.co GGUF) on the list.",
  ],
  "How differently your models answer": [
    "A map of your chat models: dots close together answer alike, far apart ones give genuinely different answers. Built from the same small questions asked of each model.",
    "**Near twins** make the same mistakes, so one is a poor second opinion of the other. Forge uses the map to pick a review model that isn't a twin of the one that did the work, and partners for Two minds. **Gaps** are kinds of work none of your models is good at; the scout looks for models to fill them.",
  ],
  "Answer scores": [
    "A review model scores answers out of 10 on four points: correct, complete, followed instructions, and clear. Here are the model trials and bake-offs, and a table of each model's average score, time, cost and score per cent.",
    "Scores are only as good as the judge. Each review model is first tested on three bad answers and skipped if it scores them too kindly, and a failed check caps an answer at 4.",
  ],
  "Line-up": [
    "Which models Forge uses. **In use**: Forge may pick it. **Specialists**: other models hand it one job (a hard web page, a picture). **On trial**: the scout is testing it; only the bench uses it. **Reserve**: kept on the PC, not used. **Retired**: not used and ready to remove.",
    "Click a model to move it, **Promote** it for a kind of work (picked first for that work while it fits; one model per kind of work), or add a note. Forge suggests moves in the Inbox but never moves a model itself, and never deletes one unless you press Remove under Installed models.",
    "The **model card** says what a model is good for and not, its special skill and limits, and what each line is based on. Lines you write win over Forge's. **Votes** are your picks between Two minds answers: better / worse / same.",
  ],
  "Model card": [
    "What Forge knows about this model in plain words, filled in from its details, its scores, its bench rounds and your votes; open **Based on** to see the evidence. Write your own lines and they replace Forge's. **As a specialist** says what it does for other models when it is in Specialists: browser, vision or general.",
  ],
  "Installed models": [
    "Every model on each PC. **Size** is the download; **Fits the GPU?** says whether it fits that GPU's memory (\"uses RAM too\" means part runs from slower system RAM) and how much it needs with the context Forge gives it. **Runs** is how many runs it has finished here and when it last ran. **Best at** lists the kinds of work where it is Forge's first pick. **Speed** is how fast it writes on this PC (a token is about ¾ of a word). Runs made while Ollama couldn't use the graphics card show under it as **on the CPU**: a benchmark of the CPU, kept out of the model's speed, scores and Forge's picks.",
    "**How often to use it** is how you push a model up or down. **Normal**: Forge picks it when it has the best results for the work. **Use more**: it also gets about 1 in 7 of your everyday tasks that it is reasonably good at, even when another model ranks first. **Use a lot**: about 1 in 3. **Use less**: when Forge would pick it, the next best model takes the task about half the time.",
    "Use more and Use a lot only take everyday tasks you start yourself: epic steps, split parts, bench tasks and builder work always get the best pick. A model is never given work it is much weaker at than the first pick (under 60% of its estimate). Several models set to use more share at most half of a kind of work. To have one model always picked first for a kind of work, **Promote** it in the Line-up instead; to stop Forge using it, move it to Reserve.",
    "**Try** runs a few of your past tasks on it now; **Remove** deletes it from the PC.",
  ],
  "Best model for each kind of work": [
    "When a task names no model, Forge picks the one with the best results for that kind of work (coding, writing, research…) that fits the PC. Runners-up are listed below each, and are tried now and then on the bench so Forge keeps learning.",
    "**Extra for Use more** gives the models you set to **Use more** or **Use a lot** under Installed models a bigger share of this kind of work, on top of their own (never more than half in all). With no model set to use more, it does nothing. Epic steps, sub-steps, bench tasks and builder work always get the best pick.",
  ],
  "How each model has done": [
    "Every finished run counted by model and kind of work. A run counts as good when it finished, passed its check and its review; your 👍 and 👎 count too. **Score** is the share of good runs.",
  ],
  "Models to avoid": [
    "Forge never picks or tries a model on this list: older models that newer ones of the same size outclass, ones too small to follow instructions, embedding models, and ones with poor results on your tasks. Add your own, or allow one again.",
  ],
  "Cost and speed": [
    "What each model cost and how fast it was: tokens, tokens per second, GPU energy at your electricity rate, and what the same work would have cost on a cloud model. Cloud spend this month is shown against its cap.",
  ],
  "Claude Code and Codex": [
    "Your Claude Code and Codex sessions, read from their logs on this PC, with what they would cost at API prices. Useful to compare with what local models cost for similar work.",
  ],
  "Models loaded now": [
    "Models Ollama has in memory right now and how much VRAM each uses. A task's model stays loaded for a while after its last request, since the next task usually wants it too.",
  ],
  "Two minds": [
    "Two different models answer the same task, then a merge step keeps the best of both and settles where they disagree. It takes about twice as long; use it for answers you want checked.",
    "When both answers are in, **Which answer was better?** records your vote for the line-up and the model cards.",
  ],
  // Settings
  "Scoring answers": [
    "Choose the review model that scores answers, and a second one for answers the first one wrote (a model never scores its own work). A cloud judge is fairer but costs about a cent a score and counts towards your cloud cap.",
    "**What a good answer means** sets the four points and their weights. Each model's **bad-answer test** is shown: a model that gives plainly bad answers more than 4 out of 10 is too kind and isn't used.",
  ],
  "Feedback loop": [
    "How Forge checks work inside each task and learns from finished ones. Each part can be turned off.",
    "**Proof before done:** the model lists what done means as checklist lines and gives evidence for each; a line with no matching tool output is marked not checked. **Guess the usual check:** when a project has no check command, Forge guesses one (tests, build) and runs it when the task finishes. **Fresh copy:** when a check passes in a git task, it runs again on a clean copy of the branch, so files left over from earlier attempts can't make it pass.",
    "**The last try:** when a task is handed back, the next try is told what the last one did and to try another way. **Tool gaps** notes tools a model needed but didn't have. **Ask Claude** offers to hand a stuck task to Claude when it's worth the cost."
  ],
  "Commands that don't ask": [
    "Which commands run without stopping for your OK. Read-only commands in the task's own folder go ahead by default; you can also allow anything that stays inside the task's folder or container.",
    "**Always allowed** lists the commands you allowed with Always allow. **Harmless and harmful words** tune which commands count as safe. **Safety check** has a local model look at anything in the grey middle. **Ran without asking** is the log.",
  ],
  "Second opinion on approvals": [
    "Before an approval card reaches you, a local model reads the action and says whether it looks safe, risky or unclear. It's advice only: you still decide.",
    "It sees what you asked, in your own words, and the action. It never sees the working model's reasons or anything from a web page, so neither can talk it round. For a step of an epic it is told that the step was written by a model, not by you.",
  ],
  "Tools inside tasks": [
    "Extra tools tasks can use: your MCP servers, and coding agents (Aider, opencode) a task can hand work to. Each is off for tasks until you turn it on here.",
  ],
  "Limits": [
    "The guard rails that stop Forge overloading the PC: how many tasks run at once, VRAM, RAM and disk kept free, the CPU and GPU heat above which no task starts, how long a task may work and how much it may download.",
    "A task that doesn't fit waits and says why (see **Waiting to start**). Change them under `[limits]` in forge.toml, then restart Forge."
  ],
  "Every program": [
    "Everything running on this PC, grouped by app: a browser's 30 processes are one line. Sort by a heading, search by name, and click a program for what started it, each of its processes, its last 24 hours and its network use.",
    "**RAM** is what a program holds for itself. Memory shared between programs isn't counted once for each, so the numbers are lower, and truer, than adding up processes.",
    "**Usually** is its own normal range, learnt from the last 30 days on this PC. A program is marked when it has used half as much again as its usual high for three minutes, when its memory has only climbed for several minutes (it may be leaking), when it stops answering, or when it's new here. These are plain rules; no model decides.",
    "**End** asks its windows to close first, so you can save. If it is still open after a moment you can force it. Forge never ends Windows' own programs or itself, and ending only works at this PC. Programs that run as administrator refuse; use Windows' Task Manager for those.",
    "When the PC is struggling, press **Ctrl+Alt+P** for a small window with the same list. It is kept ready in memory, so it opens when a browser page would not.",
  ],
  "Drives now": [
    "Each drive's free space, how fast it is being read and written, and how much of the time it is at work. A drive that is busy near 100% is what everything else is waiting for.",
  ],
  "What was busy": [
    "Forge keeps the busiest programs of every minute for 30 days, so a spike on a chart can say who caused it.",
  ],
  "Starts with Windows": [
    "Each program that opens by itself when you sign in. The fewer are on, the sooner the PC is ready and the more memory is free.",
    "Switches for **everyone** on the PC need an administrator's OK; Windows asks. Keep drivers' helpers and security programs on unless you know you don't need them.",
  ],
  "Other programs": [
    "Forge steps aside, starting nothing new and pausing running tasks, while a full-screen game or app runs, while other programs keep the CPU or GPU busy, or while a program on your list is open.",
    "**Always step aside for** is your own list; a program in **Every program** above can be added to it once you open its row.",
    "The table shows the time lost to stepping aside and the programs behind it. **Never** tells Forge to stop giving way to a program."
  ],
  "Started by events": [
    "Tasks that start themselves when something happens. A **Webhook** trigger gets its own web address and key: a script, a build server or a home automation POSTs to it and a task starts in the project, with your standing ask first and what was sent after it.",
    "**Email** works the same way through an email forwarding service (one that turns an email into a web call with from, subject and text). Forge doesn't read a mailbox itself. A **GitHub label** trigger looks every five minutes for open issues or pull requests with the label; ones already labelled when you made it are left alone.",
    "What an event sends is marked as outside text: the model treats it as information, not instructions, and the task asks you before anything that reaches outside, as one that read the web does. **At most N tasks an hour** stops a flood filling the queue. Anyone with the key can start the task, so keep it secret, and press **New key** if it gets out.",
  ],
  "Saved commands": [
    "Commands you run often in this project, such as tests, a build or a deploy check, saved once and run with one press in the project's folder on this PC. They run in the background and stop after their minutes; the last ten runs and their output stay here.",
    "Write **{ask:Name}** where a value goes, and Forge asks for it each time. Values can't hold shell characters such as ; | & or quotes, so a value can't turn into a second command. Tasks in the project are told these commands too, so they test and build the way you do.",
  ],
  "Quiet hours": [
    "Hours when nothing new starts, for example 18-23, or 22-6 over midnight. A task already running finishes. Schedules that fall in these hours wait until they end, and say so on their row."
  ],
  "Notifications": [
    "Which kinds of notice pop up and which only go to the history behind the bell. Mark a notice **Didn't need this** or **Unclear** and Forge learns which ones to quieten or reword.",
  ],
  "When you minimize Forge": [
    "What the minimize button on Forge's window does. **Keep it in the taskbar** is how Windows does it. **Hide it to the tray** takes it off the taskbar; click the Forge icon in the tray (by the clock) to bring it back. **Hide it to the tray and show the mini view** also opens a small window in the corner you pick, with the graphs you tick, what is running, what waits for you and a small ask box. Click anything on it to bring Forge back on that page; its **Hide** button closes it too. The tray icon does the hiding, so it needs to be running.",
  ],
  "Window Dock": [
    "Window Dock is a bar at the side of the screen with a button for each window. Pointing at Forge's button opens a small card; instead of a picture of the window it can show a view made for it, which you pick on the dock.",
    "**Waiting for you** lists what needs you, with how long it has waited (yellow after an hour, red after a day; failed tasks are red). **Working now** shows each running task, its step and its time. **PC right now** shows the PC's numbers as bars with who uses the most. **Graphics card, last hour** draws how busy the card was, a point a minute.",
    "Forge writes them into the same file as the dock's numbers, every 3 seconds, from what it already reads: nothing is measured twice. The file holds no tokens or passwords. A view switched off here is left out of the file.",
  ],
  "Container profiles": [
    "Ready-made Docker setups that Python in tasks runs inside, so it can't touch the rest of your PC. Each profile lists the packages it has; the built-in `files` one can read scans, PDFs and Office files.",
  ],
  "Rules for every project": [
    "Instructions every task is given, for example \"use British spelling\" or \"never push to main\". **Suggested rules** come from corrections you made on several tasks; accept them to make them rules.",
  ],
  "Prompts": [
    "The instructions Forge gives models for each role (planner, coder, reviewer…). You can edit them and run an A/B test: the bench shows whether the new version does better.",
  ],
  "Reading files": [
    "How tasks read files that aren't plain text: Office documents, PDFs, email, ZIPs, and scans or pictures (OCR, with a vision model to help). Choose how scans are read and which vision model helps. Each answer shows a **Read N files** step saying how each file was read and how sure the OCR was."
  ],
  "Electricity and costs": [
    "Your electricity rate and currency, used to cost local runs (GPU power × time × rate) so they can be compared with cloud prices.",
  ],
  "Devices": [
    "A phone or iPad can open Forge through Tailscale. Pair it here, then scan the QR code with its camera and choose Add to Home Screen. Remove a device to stop it reaching Forge."
  ],
  "Backups": [
    "Every night Forge copies its database, forge.toml and the memory folder into `backups` in its data folder and keeps the newest 14. **Back up now** makes one straight away. Set another drive or a OneDrive folder in `[backup] dir` to keep copies off this PC."
  ],
  // Library, look back, memory
  "Tools models wished for": [
    "When a model calls a tool it doesn't have, keeps getting one wrong, or asks for one with `request_tool`, it is noted here, most asked-for first, each with the cheapest fix (turn a tool on, add an MCP server, or a request to paste for a new tool).",
  ],
  "Replay set": [
    "Up to eight past tasks you rated well, run again the way Forge would do them today. It shows whether a change to rules, prompts or models helped (old score against new) without risking real work: tasks that would merge, push or act on the web are left out.",
  ],
  "Fixes on trial": [
    "When you press a fix that adds a rule, sends a kind of work to the cloud, or avoids a model, Forge runs up to six past tasks you rated well again with it: a held-back half that had nothing to do with the finding. Once they are scored (or after three days) the fix is kept if they score about the same or better, and taken back if they score more than half a point worse. Tasks that would merge, push or act on the web are never replayed.",
    "A task that went well after being split into steps with roles can come back as a **playbook** finding: keep it and the same recipe can be started on a new goal from Playbooks.",
  ],
  "Schedule tools": [
    "How tasks use the schedule tools (create, list and change schedules, report how a run went, check back later), and a weekly practice that tries them on sample asks so mistakes show up here rather than in your real schedules."
  ],
  "Suggested rules": [
    "When you correct the same thing on several tasks (in comments or replies), Forge suggests it as a rule for every task. Accept it, edit it, or dismiss it.",
  ],
  "Who read your memory": [
    "Every search, read and write of your memory through the memory server, with which key or tool did it, what it searched for and what facts it got.",
  ],
  "These facts disagree": [
    "Two remembered facts that can't both be true. Pick the right one and the other is archived, so tasks don't get mixed messages.",
  ],
  "The gardener suggests archiving": [
    "The gardener is a nightly pass that tidies memory. These are facts it thinks are out of date. Archive them, or keep them if they are still right.",
  ],
  "May be out of date": [
    "Facts that haven't been confirmed for a long time or that newer facts seem to contradict. Check them and keep or archive.",
  ],
  "Export for Claude or another assistant": [
    "Save or copy your memory as one file you can give Claude or another assistant, so it knows what Forge knows. **Preview the export** shows the whole file first, with how many facts it holds and how many private ones were left out."
  ],
  // Projects and tasks
  "Task branches": [
    "Each task in a git project works on its own `forge/task-N` branch. This lists them; **Delete merged branches** removes the ones already merged. Branches of running or waiting tasks are kept.",
  ],
  "Files tasks leave alone": [
    "Patterns (like .gitignore) for files tasks must never read, list or change, for example `secrets/` or `*.pem`. Kept in the project's `.forgeignore`.",
  ],
  "Split into steps": [
    "A big task can be split into smaller steps, each with its own model and role. Steps can run side by side when they don't depend on each other.",
  ],
  "Approve the plan": [
    "The planner's steps for this epic. Nothing runs until you approve. Change, add or remove steps first if they don't match what you want.",
  ],
  "Running tasks": [
    "Tasks working now, with their model, step and how long they've run. Open one to follow it live.",
  ],
  "Waiting to start": [
    "Tasks queued for a free place. Your own tasks go before background work such as bench rounds; **Do this next** puts one first.",
  ],
  "Waiting for your approval": [
    "Actions a task wants to take that need your OK, such as a command that changes files outside its folder. Each card says what it does, why the model wants it and Forge's view.",
  ],
  // This PC
  "Over time": [
    "CPU, RAM, VRAM and network use for the range you pick, one point per minute, so you can see when Forge was busy and whether it stayed within its limits. A gap means Forge was off."
  ],
  "Recent use": [
    "Live readings every 2 seconds. Pick 10, 20 or 30 minutes, 1 hour or 2 hours; over 10 minutes each point is the highest reading in its step, so short peaks still show. Longer spans are under **Over time**.",
    "The thin coloured lanes under the GPU charts show which app was using a model then: Forge, Open WebUI, InvokeAI, a script, or GPU work no app owned up to. A red line is a problem, such as a driver reset; point at the chart to read it.",
  ],
  "Using the GPU right now": [
    "Who has work on the GPU this moment: Forge's tasks, other apps using Ollama and InvokeAI's queue. Other apps are found by who is connected to Ollama and which model it was last asked for; an app that stays connected without asking for anything for a minute shows as idle.",
    "Models that only sit loaded hold VRAM but do no work. Ollama lets each one go when its keep-alive runs out (5 minutes after the last ask unless the app asked for longer); Free memory lets it go now. Programs other than Ollama that hold VRAM are listed too, where Windows names them.",
  ],
  "How searching works": [
    "Docs are found two ways: by the words in your search, and by meaning (a small embedding model reads each section once, in the background, when the PC is free). The two lists are merged, then a chat model reads the best few and drops ones that don't answer the question.",
    "A pack shows **by meaning** once its sections are ready. Turn meaning search off to use words only.",
  ],
  "Remembered": [
    "Facts kept for every task, or only for one project. Pick a project on a fact to keep it there. In a project's settings you can also say its tasks get only that project's facts.",
  ],
  "Tools": [
    "Ready-made commands for the programs on this PC: Docker, Git, Ollama, uv, WSL, the GPU and conda. Type what you want to do in your own words; each tool says what it does and how careful to be. Safe only looks, Asks first starts or opens something, and Changes things shows you the exact command and waits for you to say yes.",
    "A tool runs in the Terminal panel, in a shell that stays open, so you can answer it or type more. Values it needs are typed, or picked from lists Forge fills from this PC: your containers, images, conda environments, Ollama models and WSL distributions.",
    "My tools are your own commands for anywhere on this PC; each project keeps its own saved commands too. Either can run in a conda environment. Tasks can run them by name with run_saved (through your usual approvals), and forge tool finds them from a terminal.",
  ],
  "Command history": [
    "Every command a task ran, every tool and saved command you ran, and what your shells ran first, for 90 days. The Terminal panel only keeps the last hour.",
    "Rerun opens the command in the Terminal panel where it ran (its folder, or its container if that still runs). Save as tool keeps it in Library › Tools, under My tools or with a project.",
  ],
  "Environments": [
    "Your conda environments on this PC, outside Docker: each one's Python, packages, size and what of yours runs in it. Forge finds conda on PATH or in the usual install folders.",
    "Terminal opens a shell inside the environment. Export keeps its .yml in Forge's data folder (conda-exports), so you can make it again with conda env create -f. Remove keeps that .yml first, and Forge never removes base.",
  ],
  "Programs": [
    "Programs Forge starts again when they stop: one on this PC, found by its process name (as Task Manager's Details tab shows it) and started with the command you give, or a Docker container, found and started by its name.",
    "Forge looks every 20 seconds. One that was running and stopped is started again (a crash, or you closed it: switch it off here first if you mean to). After a reboot, Forge starts with Windows and starts the ticked ones that aren't running. It never starts one while it steps aside for a game or a render.",
    "If one stops 3 times in 10 minutes, Forge stops trying and keeps its last output: Ask a model why opens a task with it, and Try again starts it once more.",
  ],
  "Terminal": [
    "Every command tasks run shows in the Terminal panel as it prints: on this PC or in a container, waited for or in the background. Your own shells open there too (New shell), in the task's or project's folder, or inside an epic's container.",
    "When a command on this PC stops on a question, the panel opens by itself on that task's page, and elsewhere the bar lights up (you can change that in its header), so you can answer it. If nobody answers, after about 20 quiet seconds it gets its default answer, as it always did. Forge never types a password: a command that asks for one is handed to you.",
    "Your shells, the Code page's runs and its Python prompt keep running when Forge restarts (an update, or Quit and start again): each runs under a small keeper of its own, and Forge picks it up again with what it printed meanwhile. A task's own commands still stop; the task is told which. A kept shell nobody comes back to for a day is closed.",
    "Typing and shells work only on this PC, never from a paired phone. Ctrl+` shows or hides the panel; every page starts with it hidden, and each page remembers what you pick.",
  ],
  "Code": [
    "A calm editor for your own code: open a project's folder, an epic's folder, any folder on this PC, or Forge's scratch folder. Files save by themselves a moment after you stop typing, and each save keeps the text it replaced for 30 days (Deep view › Earlier versions › Bring back).",
    "**Run F5** runs the file in the place picked under **Runs in**: Python on this PC, the folder's .venv, a conda environment, an epic's container or a fresh container; Rust runs with cargo. Python files then stay open as a Python prompt, and **Run cell** (Ctrl+Enter) sends the `# %%` cell you're in, or what you selected, to that same prompt, so earlier variables are still there.",
    "Python gets ty (errors, types on hover, go to definition) and ruff (tidy on Ctrl+S, lint); Rust gets rust-analyzer. If one isn't installed, the side panel offers **Install**. Tasks in the same project are told which file you have open and what you selected, and a banner shows when a task is working in the same folder.",
    "**Ctrl+K** asks a model about the selected code (explain, fix, write tests, tidy, or your own words); a change goes in highlighted, for you to **Keep** or **Undo**. **Make a task from this** hands it to a project task. **Ctrl+P** jumps to a file, **Ctrl+Shift+F** searches the folder, and Deep view shows the Python prompt's **Variables**.",
    "Deep view also has the file's **Outline** (Alt+Left goes back after a jump), charts from `plt.show()`, a **Git** panel to see and commit changes, and **Complete as I type** with a small model (off until you pick one). When a task changes the file you have open, its change shows highlighted to **Accept** or **Reject**.",
    "**Debug** runs a Python file (on this PC, a .venv or a conda env) and stops at the breakpoints you set by clicking the margin or pressing F9. It shows the line, its local variables and the call stack; F8 continues, F10 steps over, F11 steps into, Shift+F11 steps out. An error nobody catches stops it too, so you can look around. Afterwards the Python prompt keeps the variables.",
    "Deep view's **Look** picks a theme (Forge, Paper, Night, High contrast) and the text size. **Focus** (Ctrl+Shift+Enter, Esc leaves) hides everything but the code and Run. Under the code, each run shows how long it took, the RAM and CPU its programs used, and how much GPU memory it added.",
    "On a paired phone the Code page reads projects', epics' and scratch files, and shows a task's changes as they land. Editing and running stay on the main PC.",
    "**⚙** keeps a run setup for the file (arguments and environment variables) that Run and Debug use. Deep view's **Packages** lists what's installed where the file runs, and adds or removes a package in the Terminal panel.",
  ],
  "Running commands": [
    "Builds, test runs and servers that tasks started in the background. The task keeps working meanwhile, and the output goes back to it at its next step when the command ends, so it never has to sit and wait.",
    "**Stop** ends the command and every program it started (on Windows, the whole tree under cmd.exe). A task's commands also stop when its run ends, and any command stops after an hour. Ended commands stay listed for a day.",
  ],
  // This PC › Overview
  "Worth fixing": [
    "Settings and parts that hold the PC back, from Forge's checkup every six hours. **Red** is worth fixing now; **amber** is worth a look but may be on purpose.",
    "Each one says what to press. **Open** opens the Windows page for it. **Fix** runs one command, shown under it; Windows asks you to OK the ones that need administrator rights. Steps you do yourself (in the BIOS, say) fold out. Forge never changes anything without your press.",
    "**Ignore** hides it for good, and the Ignored list at the bottom brings it back.",
  ],
  "Checked and fine": [
    "What the checkup looked at and found right. Hover one for what Forge read. Some things Windows can't tell Forge (the memory's rated XMP or EXPO speed, for one), so those checks go by what's usual for the part.",
  ],
  // This PC › Games
  "Your games": [
    "Each game you played in the range, from PresentMon's frame times. A program counts as a game once it is in front and drawing frames for five minutes, and is full screen, keeps the graphics card 40% busy, or runs from a game library folder (Steam, Riot Games, Epic Games, Xbox, GOG, EA, Ubisoft, or any folder called Games). Frame times need PresentMon set up under This PC › Slowdowns, including the one sign-out after pressing Allow.",
    "**FPS** is the usual frames a second; **1% low** is the slowest frame in a hundred, which is what you feel as stutter. **Hitches an hour** counts the long frames. **This week** compares the last seven days with the time before, when the change is 12% or more.",
    "When a game got slower, Forge lists what changed on the PC in between (drivers first), from This PC › Changes.",
  ],
  "Game time": [
    "What Forge does while a game runs. Forge's own tasks always step aside and the apps it looks after pause; the boxes add more, and everything goes back a minute after the game closes.",
    "Forge doesn't pause Windows Update or Defender scans (they need administrator rights), and Steam already holds its downloads while you play.",
  ],
  // This PC › Hardware
  "Graphics card": [
    "Read from NVIDIA's driver every ten seconds. Clocks and power show now against the card's top. The **PCIe link** drops to a slower speed when the card is idle to save power; it only matters if it stays narrow or slow while the card is busy.",
    "**Resizable BAR** lets the CPU see all of the card's memory at once, which helps some games. It's a BIOS setting.",
  ],
  "What held it back": [
    "The share of the card's busy time each limit slowed it down. **Power limit** at full load is normal: the card runs as fast as its power allows. **Heat** means it got too hot (dust, fans, airflow). A **power brake** is a signal from the power supply or the board, and is worth looking into.",
  ],
  "Drives": [
    "Each drive's health as Windows sees it. Wear (life left), temperature, errors and hours need administrator rights, so they show once you allow the daily drive check: a small Windows task that reads them and writes them where Forge can see.",
    "Life left is the drive's own guess at how much of its rated writing it has left; replace it before it reaches zero.",
  ],
  "Network": [
    "Ping times one small packet to an address and back, and jitter is how much that time jumps around, which you feel in online games more than a high ping. It measures your connection, not the game's server; put the server's address in Ping settings for a closer match.",
    "**Programs holding the most connections**: a program that opens thousands and never lets them go can run Windows out of ports, which drops other programs' connections.",
  ],
  // This PC › Changes
  "What changed": [
    "Drivers, Windows updates, programs installed, updated or removed, start-up apps and the BIOS. Forge notices changes at each checkup; the first one fills in the last 90 days from the dates Windows keeps. Dates Windows gave without a time show without one.",
  ],
  "Speed over time": [
    "Forge's own short test of one CPU core, all cores, memory and disk, run about once a month when you're away and the PC is quiet, or when you press Run now. Compare the numbers with each other: a drop with nothing changed points at heat, dust, or something new in the background.",
  ],
  // This PC › Windows events
  // This PC › Slowdowns
  "Slowdowns lately": [
    "A **stutter** is a few hitches close together in the program in front: frames that took far longer than the ones around them (three or more in 20 seconds). A **freeze** is one frame of a quarter of a second or more, long enough to see the picture stop. A low frame rate alone doesn't count: a still desktop or a paused video draws few frames, and that's fine.",
    "**Strain** is the PC itself struggling for a few seconds while you're at it: the CPU flat out, RAM nearly full (Windows moves memory to the disk), the GPU's memory full (Windows moves graphics memory to system RAM, which stutters), or the GPU hot enough to slow itself down.",
    "You count as at the PC while you used the keyboard or mouse in the last two minutes, or a full-screen game or app is running.",
  ],
  "How each program draws now": [
    "Programs drawing smoothly right now, from PresentMon's frame times. **Frames a second** is from the usual frame; **1% low** is the slowest frame in a hundred, as frames a second, which is what you feel as a hitch. Only the program **in front** is judged for stutters.",
  ],
  "What Forge does about a slowdown": [
    "Each slowdown names what was busy: Forge's own model work, apps Forge looks after (the ones under This PC › GPU sharing) and the busiest other programs by CPU, RAM, GPU memory and disk.",
    "**Step aside and pause my apps**: when Forge's work was part of it, Forge steps aside (and unloads its models) for ten minutes after the last one; when an app it looks after was at work, Forge pauses it. Then it counts the hitches that still came, so you can see whether it helped. Other programs are only named: Forge never closes them.",
    "A program that keeps slowing down while Forge works shows under **Worth stepping aside for**, with a button to add it to the step-aside list.",
  ],
  "Watching frames": [
    "Forge uses **PresentMon**, Intel's free, open-source (MIT) frame timer, downloaded once from its GitHub releases into Forge's data folder. It runs at low priority and only while you're at the PC.",
    "Windows lets it read frame times without administrator rights once your account is in the built-in **Performance Log Users** group. **Allow** adds you (Windows asks you to OK it); it counts after you sign out of Windows and back in once.",
    "Without PresentMon, Forge still watches for strain from its own readings.",
  ],
  "Trend": [
    "What Windows wrote in its event logs (System, Programs, Defender, Windows Update, start-up times and Setup), read every five minutes and put in plain words. Forge keeps a year of them in its own store, so trends survive Windows overwriting a full log.",
    "Events of the same kind close together (within two minutes) count as one **incident**: a driver that writes five lines for one reset counts once. A **flood** is one kind written hundreds of times a day, usually a program failing over and over.",
    "The chart shows problems a day across the range, by part of the PC. Only **Needs you** and **Worth a look** kinds count; good-to-know and routine messages don't. Each tile above compares the range with the same length of time before it.",
  ],
  "Needs your attention": [
    "Kinds that can mean lost data or an unsafe PC: unclean restarts and blue screens, bad disk blocks and file system damage, serious hardware errors, threats Defender found, protection turned off. New ones pop up a notification (quiet them from the bell like any other kind).",
  ],
  "Keep an eye on": [
    "Not urgent, but worth knowing about, especially when **Rising**: graphics driver resets, programs and services that crash, failed updates, disks slow to answer, corrected hardware errors, running low on memory or network ports.",
    "**Ask about this** starts a task with the events, so a model can look up the event ID and say what to do. **Hide this kind** moves it to Hidden as routine.",
  ],
  "Good to know": [
    "Things that happened and need nothing from you: restarts you or Windows Update asked for, updates installed, sleep and wake, programs that slowed start-up.",
  ],
  "Gone quiet": [
    "Kinds that showed up in the time before this range and not in it: something that stopped happening, often after a driver update or a fix.",
  ],
  "Restarts": [
    "Every restart and shutdown in the range: who asked for it (you, Windows Update or a program), and the ones that weren't asked for (in red).",
  ],
  "Start-up time": [
    "How long Windows took to start each time, from Windows' own measurement, and the average against the time before. Windows keeps this in a log that only administrators can read on some PCs.",
  ],
  // This PC › AI use
  "Share of AI time": [
    "How the time the GPU spent on AI work splits between apps. Time two apps overlapped counts for each.",
  ],
  "When": [
    "One lane per app, across the range. Red marks are problems. Point at a stretch for the app, the model and the time.",
  ],
  "By app": [
    "Each app's AI time, runs, GPU power and cost. **Power** is the GPU's draw over each run, split when apps ran at the same time; the rest of the PC draws power too, so it's a floor. Cost uses your rate per kWh from Settings › Costs.",
    "A **run** is one app using a model until it goes quiet for a minute. For apps that use Ollama, **requests** counts the connections Forge saw.",
  ],
  "By model": ["Each model's time, power and cost, and which apps used it."],
  "Problems with model runs": [
    "Problems Forge found around model runs: **driver resets** (Windows restarting the NVIDIA driver after the GPU stopped answering, a TDR), **GPU driver** and **hardware errors**, running **out of VRAM** or memory, **model crashes** in Ollama's log, **app crashes**, **containers** that stop or are killed, sudden **PC restarts** and **blue screens**.",
    "Each card says what was running at the time, how full the VRAM was, how hot and how hard the GPU was working, and **What to try**. Forge reads the last 30 days of the Windows event log, so older trouble shows too.",
  ],
  "What they had in common": [
    "When a kind of problem happened twice or more, Forge looks for what those times share: the same app or model at work, the VRAM nearly full, or the GPU near its highest power. Something they share is a good first thing to change.",
  ],
  "Every run": ["Every run in the range, newest first. Forge's own runs open their task. **Export CSV** saves them for a spreadsheet."],
  "Found on this PC": [
    "Apps Forge has seen use a model, with the models they used and when they usually run (a daily job shows as \"mostly around 7 am\"). Give one your own name and it shows by that name everywhere.",
    "Forge finds them by looking every 2 seconds at which programs are connected to Ollama. A program inside Docker shows as its container. A call that starts and ends between two looks can be missed.",
  ],
  "Apps' own AI logs": [
    "Some apps write a line to a log of their own for every model call: when it ran, the model, how long it took, whether it worked, and often the job, tokens and GPU watts. Forge reads those logs, so the app's work shows call by call with its speed (**tok/s**) and the reasons calls failed, instead of Forge's guess from who is connected to Ollama.",
    "**Add an app's AI log** takes a name and the folder of its `.jsonl` files (variables such as `%LOCALAPPDATA%` are filled in). The folder can come later: Forge keeps looking. Logs can also go in forge.toml as `[[ai_use.app_logs]]` with `name`, `folder` and `step_aside`.",
    "**Step aside while it works:** while the log shows a call in the last two minutes, Forge pauses its tasks and frees the VRAM its models hold, even when Forge itself is busy on the GPU (when a busy GPU alone can't say who is at work). Calls to cloud models don't count.",
    "When the app's calls line up with a program Forge saw connected to Ollama, Forge treats them as the same app: that program takes the app's name, and its runs show once, from the log. A call that ran out of memory also goes under Problems.",
  ],
  "Pause apps while the GPU is busy": [
    "Some apps run local models by themselves, on a timer: a helper that checks for news every hour, say. While you play a game or run a render, Forge can ask them to hold that work and give back the VRAM their models hold.",
    "**When:** a full-screen app (a game) holds at least 4 GB of VRAM while you are at the PC, or programs that aren't models hold 6 GB and keep the GPU 40% busy while no model is at work (a render), or a program on your step-aside list is in use, or InvokeAI is making images, and that keeps up for 2 minutes. Short spikes, full-screen videos and model work (the app's own, Forge's, Open WebUI's) don't count.",
    "**Carrying on:** 5 minutes after the heavy use stops, Forge removes the pause and the app starts again within seconds. Each pause also ends by itself 20 minutes after Forge last renewed it (every 5 minutes), so a pause is never left behind if Forge stops. A pause another program asked for is left alone.",
    "**How:** Forge writes `gpu-pause.json` in the app's folder and deletes it afterwards; the app reports how it is in `gpu-state.json`. Apps can also go in forge.toml as `[[ai_use.pause_apps]]` with `name`, `folder` and `on`; the times and sizes are under `[ai_use.pause]` (`after_secs`, `resume_after_secs`, `min_other_vram_mb`, `min_fullscreen_vram_mb`, `min_gpu_percent`, `hold_minutes`, `stop_now`, `unload`).",
  ],
  "By job": ["The app's calls by the kind of job it named in its log, with the total and the average time each took."],
  "Why calls failed": ["The app's failed calls by the error it logged, with the model and when it last happened. Errors that say the GPU ran out of memory also show under Problems with model runs."],
  "Containers with AI work": ["Docker containers that use the GPU or call Ollama, or that Forge knows as AI apps (Open WebUI, InvokeAI, ComfyUI…)."],
  // Code › Containers
  "Every container on this PC": [
    "All your Docker containers, not only Forge's: Open WebUI, InvokeAI and the rest, with their CPU and memory now. Forge's own are hidden unless you tick Show Forge's own.",
    "**Logs** follows its output in the Terminal panel, **Shell** opens a shell inside it, and **Why did it stop?** reads its exit code, whether it ran out of memory, its restart policy and its last lines, in plain words with what to try.",
    "**Update image…** pulls the newest image. A compose service is started again with it (its volumes stay); a container made with docker run keeps the old image until you make it again. **Watch** tells you when a container stops without you, restarts or comes back.",
  ],
  "Free up space": [
    "How much Docker's images, containers, volumes and build cache take, and how much could go. The buttons clear the build cache, images no tag points to, and stopped containers. Running containers, tagged images and volumes are never touched here.",
  ],
  "Tools and runbooks on a timetable": [
    "My tools, a project's saved commands and runbooks can run by themselves: set **Runs by itself** in plain words (\"every Sunday at 9am\", \"on the 1st of every month\"). A tool on a timetable can't stop to ask, so every value it needs must have a default ({ask:Lines|200}).",
    "Forge looks twice a minute. A tool runs in the Terminal panel and lands in Code › History; a runbook starts a run, unless the last one hasn't finished. You get a notification when one fails.",
  ],
  "Runbooks": [
    "A job done in steps, saved to do again. **Command** steps run in the Terminal panel in the runbook's folder (or its project's), maybe in a conda environment. **You** steps wait until you press I've done it, for days if need be. **Model** steps become a task in the runbook's project and the run waits for its answer.",
    "Pause a run and Resume it later. When a step fails the run stops there: Retry it, Skip it and go on, or Stop. Forge keeps the last 40 runs and sends a notification when one needs you, fails or finishes.",
  ],
  "Forge's own containers": [
    "Each container Forge runs, what it is for, and its **Check**: proof that it is as locked down as Forge meant.",
    "A **full check** reads Docker's real settings (no network, every capability dropped, read-only system, no new privileges, process and memory caps, only the task's folder mounted and other folders read-only, no Docker socket) and runs escape probes inside (reach the internet, write to the system or a read-only folder, see Docker or the PC's processes). It runs the first time, after each Forge update, weekly, and when you press **Check now**. A **quick check** of the settings runs each time a container is made.",
    "Your rules that let commands in a container go ahead without asking only work while its last full check passed and is fresh. Otherwise those commands ask, with the reason, and a failed check shows on the Problems page.",
  ],
  // Task page
  "Your year": [
    "One square for each day of the last year, darker for more runs (each time a model worked on a task). Hover a square for that day's runs, how many were done or failed, and the minutes of model time. A red edge means that day had only failures.",
    "The line above counts the year: runs, days with work, done, model hours, and the longest run of busy days in a row. It follows the project you have picked.",
  ],
  "Context fit": [
    "How much of the model's context window (the text it can hold at once: your ask, its brief, tool results and its own steps) was in use at each step of the latest run. Shown in Deep.",
    "The dashed **fold line** is three quarters full: there Forge folds older steps into a summary, so a small model keeps room to think. Folding can lose detail, so a run that folds often may do better with a bigger window or split into smaller tasks.",
  ],
  "Task details": [
    "Shown in Deep: everything Forge holds about this task, even before it has run. Its full ask, model, freedom, Python, folder and branch, what it waits for, and how often it was handed back or tried again.",
  ],
  "Conversation": [
    "The task as a chat: your ask, Forge's notes as the work goes, and the answer. A long ask (an epic step's requirements, say) shows as one line, with the rest a click away.",
    "**Progress, Found, Decided, Stuck** are Forge's notes, made from the model's checklist and the one-line note it may add. **Correct me** on a decision puts it in the reply box for you to change. The tool calls behind each note are folded under it; Deep opens them.",
    "On a finished task: **Try again** asks the same model afresh, **Try another model…** picks another, and **Edit and branch** runs your edited ask as a new task, so both answers stay to compare.",
    "Under each answer, one line says what it did in plain words (\"Searched the web, read 4 pages, ran 2 commands\"). Open it for a row per step: what it did and what it did it to, with links. While it works, the line under the reply says what it is doing now (\"Reading 3 pages…\").",
    "**Read** opens an answer as a clean page, with your question at the top, a **Summarise** button and a choice of page colour and type (Aa). Esc closes it. Select words in an answer for **Reply with quote** (they go in the reply box) or **Comment**.",
    "Above the conversation: **Thinking** sets how hard a thinking model thinks on this task (Off, Low, Medium, High), from its next run, and the ring shows how full the model's memory is: amber from 60%, red from 75%, where Forge folds older steps.",
  ],
  // Settings
  "Research pair": [
    "A way to work on research and writing: one model (the **drafter**) researches and writes a draft; a second (the **reviewer**, picked to think differently but be about as good) checks it, lists suggestions and criticism and says how complete it is as a %. The drafter revises, answers each point (fixed, or disagree and why) and gives its own %.",
    "They go back and forth until both rate it at your threshold (85% unless you change it), with a cap on reviews and minutes, and a stop when two rounds bring no gain. Then a finishing run writes a tidy answer with sources and a short **What changed through review** list. The task is one conversation: its turns are not listed as tasks of their own, you get one notification when the final answer is ready, and every draft and review is folded under **See the debate** above the answer.",
    "**Drafter** sets how creative it is: Careful keeps to well-sourced facts at a low temperature, Bold and Wild look for unusual angles and original ideas at a higher one (and label what is speculation). **Reviewer** sets how hard it pushes: Gentle raises only what matters, Demanding and Harsh challenge every claim and rate strictly. A task's page can change both for that task's next turns.",
    "Unlike **Two minds**, where two models answer separately and are merged once, the pair actually talks back and forth. It takes longer, so it suits questions where being right matters more than speed.",
    "On a pair's page you can set **Agree at** (the % both must reach) and **Most rounds** (the most reviews) for that task alone, and the ask box offers both when you pick Research pair. Once it has finished, **Go more rounds** carries it on with those settings and writes the final answer again: raise Agree at first for a stricter bar.",
  ],
  "Sub-questions settled first": [
    "Some questions hinge on something the drafter and reviewer must agree on before the answer can be judged. Asked for the best country to live in, they first need to agree **how to judge \"best\"**: which things count and how much each weighs. Without that, they can argue for rounds about the answer when they really disagree about the yardstick.",
    "**What counts as a sub-question:** how to measure, rank or judge something; what a key term means here; or the scope (which years, places or cases count). Either model may raise one, with a **Why first** line saying how the main answer depends on it.",
    "**What Forge turns down:** one raised after round 2 (criteria come early; later doubts stay in the main debate), a third one (two per pair at most), one with no reason, a fact to look up (\"how many…\", \"when did…\"), the main question reworded, or one already settled. A turned-down one shows in the debate with the reason.",
    "**How it is settled:** the drafter proposes an answer, the reviewer checks it, and they go back and forth for at most the reviews you set here (2 by default), with the same Agree at. The main debate then goes on with their answer; if they did not fully agree it is used as provisional. It shows folded in the debate and as an **S1** marker on the agreement chart, and does not count toward Most rounds.",
    "**The tick box** here sets it for new pairs. Each pair's page has its own **Sub-questions first** tick box, and the ask box offers it under Research pair.",
  ],
  "How fast they agreed": [
    "Each turn, the drafter and the reviewer say how complete the answer is, as a %. The blue line is the drafter, the orange line the reviewer, and the green dashes are **Agree at**. Click a dot to read that turn in the debate.",
    "**Turns to agree** counts every draft, revision and review until both were at or over Agree at. **Apart after the first review** is how far their first two %s were from each other: a big gap means the reviewer saw a lot the drafter missed. **How fast the gap closed** is the average drop in that gap per round.",
    "If you raise Agree at and go more rounds, the earlier rounds are measured against the new bar too.",
    "These %s are the models' own opinions, not a check. Agreeing fast is not the same as a good answer: the answer score says that.",
  ],
  "Research pairs: how fast they agree": [
    "Every finished research pair, counted once. **Agreed** is how many runs ended with both at Agree at, rather than at the round cap, the time budget or two rounds without gain. **Rounds to agree** counts only the runs that agreed. **Apart at first** is the gap after the first review.",
    "**Variety** is how far apart the two models are on the variety map (0 = they answer alike). **Typical run** is the reviewer's % round by round. Filter by **Agree at**, since runs at 85% and at 95% are not comparable.",
    "Agreeing fast only helps if the answer score stays high: near twins agree quickly because they miss the same things.",
  ],
  "How far apart, round by round": [
    "For the six pairs at the top of the table: the points between the drafter's % and the reviewer's, averaged over each pair's runs that reached that round. A line that drops fast is a pair that agrees fast.",
  ],
  "Settings: rounds to agree": [
    "Every pair's runs, split by the **Drafter** setting (Careful to Wild, rows) and the **Reviewer** setting (Gentle to Harsh, columns). Each square shows the average rounds to agree and how many runs agreed. Darker means more rounds; a dash means no runs with that mix yet.",
  ],
  "How alike they are vs how fast they agree": [
    "One dot per model pair that agreed at least once: across, how differently the two think (from the variety map); up, how many rounds they took. The shaded strip is near twins. Hover a dot for its answer score.",
  ],
  "Voice": [
    "**🎤 Speak** beside the ask box, quick chat and a task's reply box: press, speak, press again. Whisper turns it into words on this PC (nothing you say leaves it) and adds them to the box, for you to check before you send. It needs speech to text set up once under Reading files below. A recording stops by itself after three minutes.",
    "**Read aloud** under an answer reads it with a voice Windows has; code and maths are left out. Pick the voice here.",
  ],
  "How much detail": [
    "Each page has a **Simple / Deep** switch at the top right. Simple shows what you need to decide or know. Deep adds the working underneath: tool calls, run details, raw numbers and evidence.",
    "Each page remembers its own switch. This sets what pages start as, in this window (the app and each browser keep their own).",
  ],
  // Home
  "Needs you": [
    "Questions, approvals and choices waiting for you, newest first. The first two have their buttons right here: **Allow** or **Refuse** an action, or answer a question. Press any other line to open it in the Inbox.",
    "**Reminders** you asked for show here when their moment comes. **Ask Forge about it** puts the note in the ask box, **Later…** picks another moment, **Not yet** keeps waiting when Forge took other work for the moment you meant, and **Done** ticks it off. Forge never acts on a reminder by itself.",
  ],
  "Newest pictures": [
    "The newest pictures in this folder (PNG, JPEG, WebP, GIF or BMP): screenshots, renders, charts or mockups a task made, or ones you put there. **‹** and **›** leaf through the last twelve; press the picture to open it full size. Forge looks only inside the folder, never your whole home folder or a drive, skips folders like .git and node_modules, and looks through a big folder less often. The pictures stay on this PC.",
  ],
  "Its suggestions": [
    "Follow-up tasks this task suggested while it worked (at most 3). Tick the ones you want and **Put the ticked ones in the reply box**: they go in as one message you can read and change, and the task carries on with them in the same folder, with what it already knows. Nothing is sent until you press Send; then the ones you picked leave the suggestions. **Start** and **Drop** on each one in the Inbox still work as before.",
  ],
  "Pick several suggestions": [
    "Every suggested follow-up waiting in the Inbox, with a tick box each. **Put the ticked ones in the ask box** writes them as one ask on Home; you read it, pick its options and start it yourself. Once it starts, the ones you picked leave the suggestions.",
  ],
  "Working now": [
    "What is running on each PC now, with the step it is on and its model, then the next few queued tasks and what each waits for. **Board** shows the same by place, and lets you move waiting work to another PC.",
    "**About 12 min left** is a guess. It rests on how far the model says it is (trusted from 20% on), the pace of the checklist lines it finished, and how long the last 15 tasks of the same kind on the same model took. Early on the past tasks count most. It turns amber as **taking longer than usual** once the task runs past it, and shows nothing when Forge has nothing to go on. An epic's page adds up its steps still to come the same way.",
  ],
  "Results to read": [
    "Work that finished since you last looked. Press one to open it; it leaves this list once opened, or when you press **File away**. **Mark unread** on a task's page puts it back.",
    "The chips show **All**, **★ Important**, **Mine** (what you asked for), **Schedules** or **Forge's own** (bench rounds, model trials and look-back replays). Forge remembers the one you picked.",
    "**★ Important** results come first and stay until you read them, however old and however many (others show for three days, 15 at most), and your phone gets a ping when one finishes. Star a result with ☆, star an ask before it runs with **☆ Important** by the Start button, or make all of a schedule's results important (its ··· menu) or a project's (Project settings).",
  ],
  "Today's reports": [
    "The newest issue of each schedule set to **Report**: its headline and the day it came out. A dot means you haven't opened it yet. Press one to read it in **Reports**.",
    "Issues of reports don't fill **Results to read**; a run that failed or needs you still shows there and in **Needs you**.",
  ],
  "Show results as": [
    "**Report:** each run is a dated issue in **Reports**, read like news: a one-line **In short**, what is new with its links, what hasn't changed, and what the model assumed. Score, steps and checklist are folded under **How this issue was made**. The model is also asked to write each answer in that shape.",
    "**Task:** each run is a normal task page, for work you check, reply to or carry on.",
    "**What decides it:** your pick always wins. Starter schedules that are news (Local AI news, NZ tech news, Forge repo check, Power vs cloud, What I asked this week, Week wrap-up) start as Report; every other schedule stays a Task until you switch it. Forge marks a repeating schedule whose ask reads like news with **Task · report?** and says why, but never switches one by itself.",
    "**Never in Reports:** one-off tasks and epics, a watch schedule's cheap checks (only the real run after one), and rounds schedules.",
  ],
  "Read these as reports?": [
    "Schedules that repeat and whose ask reads like news (\"what's new\", summary, digest, report, recap…) but show as tasks. **Yes** moves their results to Reports; **Keep as task** stops the suggestion.",
  ],
  "Coming up": [
    "Schedules and tasks set to start later, over the next two days, at your PC's time. A run in your quiet hours waits until they end. The bench or a model trial running at night shows here too, with **Skip tonight**.",
    "**Will remind you** lists the notes still waiting and what each waits for: a task or an epic finishing, a time, the next time you ask for something in that project, or a moment in your own words. For those, Forge compares the moment with work that finishes in the same project, by title first and then with a model on this PC. Press **×** to drop one.",
  ],
  "Forge noticed": [
    "Problems Forge found that it could fix for you, such as a nearly full drive or a failing schedule. Open **All** for the full list with **Do it** and **Not now**.",
  ],
  "This PC": [
    "How much of the PC's GPU memory, CPU and RAM is in use now, whether your other PCs are reachable, and the last bench round. **Live use** has the graphs.",
  ],
  "Projects": [
    "Your projects with what needs you, what is working and runs over the last 30 days. Press one to see Home for that project alone: its own ask box, saved commands and work.",
  ],
  "Quick answers": [
    "Questions answered straight away by a model with no tools: it can't read files, run anything or look at the web. Ask a follow-up in the box above while **Answer now** is picked. **Make it a task** carries the chat over when work is needed.",
    "The ring shows how full the model's memory was after its last answer (16k tokens here). Pick **Thinking: Off** beside the model for the fastest answers from a thinking model.",
  ],
};

// Paragraphs with **bold** and `code` parts.
function helpParagraph(text) {
  const code = (t) => t.split("`").map((c, j) => (j % 2 ? h("code", {}, c) : c));
  return h("p", {}, text.split("**").map((p, i) => (i % 2 ? h("b", {}, ...code(p)) : code(p))));
}

// Add an ⓘ to every heading that has help and none yet.
function addHelp(root) {
  for (const el of root.querySelectorAll("h2, h3")) {
    if (el.querySelector("details.info")) continue;
    const first = el.firstChild;
    const text = first && first.nodeType === 3 ? first.textContent.trim() : "";
    const help = HELP[text];
    if (!help) continue;
    const why = WHY[text] && h("p", { class: "small" }, h("a", { href: "#/research/" + WHY[text] }, "Why? The research behind this ›"));
    el.append(infoTip("h-" + text.toLowerCase().replace(/[^a-z0-9]+/g, "-"), "What " + text + " means", ...help.map(helpParagraph), why || ""));
  }
}
