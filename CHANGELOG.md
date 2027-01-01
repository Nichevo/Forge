# Changelog

What changed in each version of Forge, newest first. Each release's notes on
GitHub, and the **What's new** section in Settings › Updates, come from this
file, so every pull request adds its lines under the version it will ship in.
Each heading carries the day that version came out, as `## 0.91.2 (2026-12-19)`;
Settings › Updates lists the earlier versions with their dates too.

## 1.13.0 (2027-01-01)

Forge is now a proper task manager.

- **Every program.** This PC › Live use lists everything running, grouped by app, with CPU, RAM, disk, GPU, VRAM and network, a graph of the last ten minutes and a search box. Sort by any heading. Click a program for what started it, each of its processes, its last 24 hours and its network use. The order holds still while your pointer is over the list, so the row you press is the one you meant. It replaces the table of the eight busiest programs; **Always step aside** and **Never** are in each opened row. Everything else on the page is still there, and the CPU, RAM, VRAM and network tiles have gained a graph.
- **End.** Asks a program's windows to close first, so you can save, and offers to force it only when it stays open. It can also end everything the program started, or one process of it. Forge never ends Windows' own programs or itself, each End goes in Forge's log, and ending only works at the PC itself, not from a phone. Programs running as administrator refuse; Forge says so.
- **Is this unusual?** Forge keeps how much each program uses by the hour for 30 days and shows its usual range beside it. A program is marked when it goes well above its own usual for three minutes, when its memory or open handles only climb (it may be leaking), when it stops answering, or when it is new here. They are plain rules; no model decides. It takes 20 hours on 4 different days before anything is called unusual.
- **What was busy then?** Click a moment on a Live use chart to see the busiest programs of that minute, for the last 30 days (from this version on).
- **The quick window.** **Ctrl+Alt+P**, **What's going on** in the tray menu, or `forge-desktop --quick` opens a small window of its own with the same list, what stands out, and End. It is a native window kept ready in memory at a high priority, and it lists programs by itself, so it opens while the PC is struggling and works when Forge's service doesn't answer. Type to search, arrows to pick, Delete to end, Esc to close.
- **Network per program.** Today and the last 30 days, from the records Windows already keeps, so the history is there from the first day where Windows lets Forge read it. They are totals, not a live speed.
- **Drives now.** A card for each drive: free space, read and write speed, and how busy it is. Which program is using which drive isn't shown, because Windows only tells an administrator.
- **Start-up.** A new tab lists what starts with Windows, each with a switch, the same one Task Manager has. Ones for everyone on the PC ask for an administrator's OK. Windows services and scheduled tasks aren't listed.
- **RAM is counted properly.** A program's RAM is now what it holds for itself. Before, memory shared between an app's processes was counted once for each, so browsers and other many-process apps read too high, also in what Slowdowns blamed.

## 1.12.1 (2027-01-01)

- **Library updates.** Most of Dependabot's grouped update (which didn't build) is taken here, with Forge changed to fit: directories 6, nvml-wrapper 0.13, rusqlite 0.44, toml 1.2, cron 0.17, ratatui 0.30, base64 0.23, lopdf 0.48, cfb 0.17, calamine 0.41, quick-xml 0.43, fax 0.3 (fax-coded PDF pictures), getrandom 0.4, sha2 0.11 (sandbox and schedule names come out the same as before), qrcode 0.15, tokio-tungstenite 0.30, and every compatible update in Cargo.lock.
- **Left for later**, each needing a larger change and a try on Windows: sysinfo 0.40 (every reading of CPU, memory and programs changes), axum 0.8 (the way every API address is written changes), windows-sys 0.101, mail-parser 1.x and symphonia 0.6 (audio reading was rebuilt).

## 1.12.0 (2026-12-31)

- **What's wrong?** A new tab, This PC › What's wrong. Say what's wrong in your own words ("no sound", "printr offline": typos are fine), press one of 16 everyday problems, or click the part of a picture of the PC that's playing up (screen, sound, microphone, camera, network, printer, keyboard and USB, Bluetooth, drives, Windows Update, programs, the PC itself). Forge runs the read-only checks for it side by side and shows what each found as Problem, Worth a look, Fine or Couldn't check, with the likely cause first, **Raw output** for each check and what else to try. When your words match none of them, a model on this PC picks the closest. Ctrl+K has a **Check: …** action for each problem. The checks are Forge's own fixed scripts, with a time limit and a cap on what they may print.
- **Fixes that prove themselves.** Where Forge has a fix (start a stopped service, restart a device with Code 10 or 43, ask the router for a new address, clear the DNS cache, turn a printer's "Use offline" off, clear a stuck print queue, delete old temp files, empty the Recycle Bin, turn an adapter back on), pressing it checks again first and doesn't run if the problem is gone or changed, notes it down, runs it once, then reads the result back and says **Fixed**, **Didn't change**, **Didn't work**, **Not run** or **Not sure**. Fixes that interrupt something or can't be undone need a second press and say why. Overview's fixes now work the same way. Every fix goes on a new **Fixes Forge ran** list; one that ended Not sure, or was still running when Forge stopped, is held back until you press **Clear**, and is never run again by itself. One fix runs at a time.
- **Couldn't check is never fine.** Parts of the checkup Forge couldn't read now show on Overview as **Couldn't check**, with Windows' reason, instead of a folded note, and PC health says "Not all checked" rather than "All good".
- **Devices with a problem.** The checkup now reads Device Manager's problem codes, and a device reporting one (Code 43, Code 10, Code 28…) shows on Overview in plain words with what to try. Not plugged in (Code 45) is left out; one you turned off is only worth a look.
- **Explain a code.** Paste an error code or a whole message on What's wrong: Windows and Windows Update codes (0x80070005, 0x8024402C), crash codes (0xC0000005, -1073741819), installer exit codes (1603, 3010), Device Manager codes and blue screen stop codes (0x116) come back in plain words with what usually helps, from Forge's own list or this PC's own Windows messages. Nothing leaves the PC. Failed updates, crashes and blue screens found by the checks are explained the same way, and a command's result in a task names what a crash or installer exit code means.
- **Tasks troubleshoot with Forge's checks.** Tasks get two new tools: **pc_check** runs a problem's checks (or one check) and returns the evidence, the likely cause and which fixes Forge has; **explain_code** explains codes. A task asked to fix Windows uses them instead of writing its own PowerShell. Tasks never run the fixes: they say which one to press on What's wrong.
- **PC report.** **Copy report** and **Save report** (to the reports folder in Forge's data) give what was checked, what was found and the evidence, what Forge couldn't check, the checkup's open findings and the fixes run in the last 30 days, as Markdown to paste into a chat or a forum. Your user folder, sign-in name and PC name are left out.
- **KillerBench's checks for tasks.** KillerBench is a free, open-source Windows repair workbench whose KillerMCP gives AI tools its read-only checks. When it's installed, What's wrong offers **Add to Forge**, which adds it to forge.toml as one of your MCP servers (keeping a copy of the old file); its repairs stay off unless you turn them on in KillerBench, and Forge asks before each call.
- **Security:** html2text updated to 0.17.5 for RUSTSEC-2026-0736 (a link's address in a web page could reach the terminal unfiltered).

## 1.11.0 (2026-12-29)

- **Time left.** A running task now shows a guess at how long it has left, such as "about 12 min left", on Home's Working now, its page (with a bar), the mini view, Window Dock's Working now view and each running step of an epic. It rests on how far the model says it is (trusted from 20% on), the pace of the checklist lines it finished, and how long the last 15 tasks of the same kind on the same model took; early on the past tasks count most. Once a task runs past it, it turns amber and says "taking longer than usual". With nothing to go on it shows nothing. An epic's page adds up its steps still to start, at the middle time of the steps it finished, plus what its running steps have left.
- **Models say how far they are.** The checklist tool takes an optional percent and a few words on what the model is doing now. The percent feeds the time-left guess, and the words show as the task's current step.
- **Claude Code says what it is doing.** Connect adds hooks for each step Claude Code takes, for its helpers (subagents) and for the session closing. Home's Other tools rows now say the step in plain words (Editing main.rs, Running cargo test) and how many helpers are at work. A closed session leaves the list at once. One that says nothing for 20 minutes while working shows as quiet, with Clear, since it may have closed without saying so, and goes after 3 hours (before, a session closed mid-turn stayed "working" for 12 hours). Hooks from an older Forge show **Update reporting in** in Settings › Other AI tools. The hook gives up after 3 seconds, so it never holds Claude Code up.
- **Tick several suggestions at once.** A task's page lists the follow-ups it suggested with tick boxes: the ticked ones go into its reply box as one message you read and send, and it carries on with them in the same folder. The Inbox's Suggested group has **Pick several…**, which puts the ticked ones in Home's ask box as one new task. Once the message or ask goes out, the picked suggestions leave the list.
- **Newest pictures.** A task's page, and Home for a project with a folder, show the newest picture in that folder (screenshots, renders, charts, mockups): ‹ and › leaf through the last twelve, and pressing one opens it full size. Forge never searches your home folder itself or a whole drive, skips .git, node_modules, target and virtual environments, and looks through a big folder less often. The pictures stay on this PC.

## 1.10.0 (2026-12-28)

- **Busy or broken?** When a task's check fails, Forge now runs it again on its own up to 3 times before handing the work back. If it passes every time, the failure came from a busy PC or a flaky test, not from the step: the work counts as done, the task says so, and the check goes on a new **Flaky checks** list under Settings › Feedback loop, with the day it was first and last seen and a **Fixed** button. If it fails again, the hand-back says the failure is real. Checks that took over 5 minutes, and failures such as code that doesn't build or no tests found, are not run again.
- **Checks a step can't quietly loosen.** A model that can't make a test pass might delete it, skip it or change the check settings instead. When a step changes its tests or files that steer the check (pytest.ini, ruff.toml, a jest or vitest config, the guardrails kit…), Forge now also runs the check with those files as they were before the step, on the new code, and counts the tests in the files the step changed (a test marked skip or ignore counts as gone). Fewer tests, or old tests that fail, hand the work back once, naming the tests that went. If the ask really means the tests should change, the model says which and why, and the second time the task tells you to look before you merge. This works in folders with and without git, using the step history, and for the guardrails kit Forge runs its own copy.
- **An answer to every reviewer point.** When the reviewer hands work back, its points are numbered, and the next try has to answer each one at the end of its answer: fixed, rejected with a reason, or later. A point it skips, a rejection without a reason, or "fixed" from a coding step that changed no files counts as still open. The reviewer reads the answers with the new work, and the task's page shows every point and its answer.
- The task page has a new **Checks and the reviewer's points** card with all three, and each can be turned off in Settings › Feedback loop.

## 1.9.0 (2026-12-28)

- **Block-out times.** This PC › GPU sharing has a new **Block-out times** card: set windows of the week, such as weekday evenings 6 pm to 10 pm, when the apps you pick, Forge's tasks, or both keep off the graphics card. Pick the days (with Weekdays, Weekends and Every day buttons), a start and an end in this PC's time (an end before the start runs past midnight; the same time is the whole day), and what keeps off: Forge's tasks, every app Forge looks after, or chosen apps. While one is on, its apps are paused through their gpu-pause.json as for a game, and carry on by themselves when it ends. Forge's tasks finish the step they are on and wait, Forge's models are unloaded, and no new task starts on this PC (tasks for your other PC or the cloud go on). Each one can be turned off, changed or removed, shows "on now" with its end or when it next starts, and its pauses show in Decisions and on the timeline in their own colour.
- **Worldmodel works with GPU sharing.** Worldmodel keeps its gpu-pause.json and gpu-state.json in `%LOCALAPPDATA%\Worldmodel`, like Newsdesk, so Forge finds it and looks after it by itself. Forge now reads its extra fields: every model it has at work (it can run two at once) and how many calls, shown on Right now and credited to it in AI use. When Worldmodel's own "Let other programs pause the local AI" setting is off, Right now says it ignores pauses, Worth a look tells you where to turn it on, and Forge doesn't try to hold it for its own tasks (they step aside for it instead).

## 1.8.1 (2026-12-26)

- **Forge tells you when its window crashes.** Forge's window is drawn by Edge. When Edge crashes, the window closes or goes blank while Forge's service and your tasks carry on, and until now nothing said so. Forge now notices the crash files Edge leaves in the window's own folder, within half a minute. It puts the crash on Problems (which parts of Edge crashed, Edge's version, and where the files are) and pops up "Forge's window crashed". Click the pop-up and the window opens again. A crash found later, after an update or a restart, goes on Problems without a pop-up.
- **This PC › AI use credits each model to the right app.** A model Forge loaded for its own background work, such as a score, quick chat or the bench, could be listed under whichever app was connected to Ollama at the time. A model that one app (say Newsdesk) said it was using could also be listed under another app that was only connected. Forge's own calls now name their models, and a model an app says it is at work with in its gpu-state.json stays that app's.
- **Quieter service log.** A Windows event log that needs admin to read was written to forged.log every five minutes, over four lines with no time. It is now one line with the time, once.
- **No more "database is locked" when keeping Windows events.** Keeping events, binning tasks and changing epics now wait their turn for the database instead of failing when another part of Forge was writing at the same moment.

## 1.8.0 (2026-12-26)

- **A quick panel for the PC.** Click the CPU, RAM and graphics card meters at the bottom of the sidebar and a small panel opens beside them: live numbers for the graphics card, its memory, the CPU and RAM, who has the graphics card (Forge's tasks and each app Forge looks after, with what each is doing), Pause everything, the New tasks switch and Game time, plus links to all controls, GPU sharing, Slowdowns, AI use and PC health. Esc or a click outside closes it. Before, the meters only opened Live use; Live use is now one link inside the panel.
- **This PC › Controls.** Every lever for the PC on one page, in four groups: Hold Forge back (Pause everything, New tasks, Quiet hours), Sharing the graphics card (who has it now, Who goes first, Always step aside for, Pause apps while the GPU is busy), Games and limits (Game time, Forge's limits) and Checks you can run (PC checkup, speed test and drive checks, with Run now). Nothing moved away: each one still works where it was, and a grey line under it says where. The tray's menu has a new **PC controls** item that opens it, and the mini view has Pause 1 h (or Carry on), the New tasks switch and a Controls button.
- **GPU sharing is now under This PC**, beside Controls, instead of Settings: it is about the PC, and it was the Settings page opened most after General and Updates. Its address is the same, so links and Ctrl+K still find it. **Live use moves up** to second in This PC's tabs, after Overview, as the This PC page opened most.
- **Ctrl+K can do things, not only open pages.** Type "pause", "hold", "carry on", "checkup" or "speed" and it offers Pause everything (30 minutes, 1 hour, 2 hours or until you say), Carry on now, Hold new tasks or Start new tasks again, Run a PC checkup, Run a speed test and Open the quick panel.
- **What you use, kept for layout reviews.** Forge counted only which pages you opened each day. It now also counts, on this PC only, the cards that come into view, the buttons and switches you press, rough time on each page (it stops two minutes after your last key, click or scroll), and Ctrl+K picks and searches that found nothing, each with where it came from: the window, Home, the quick panel, the mini view, Ctrl+K or the tray's menu. Numbers in names are left out, so no task numbers or titles are kept. **Settings › Forge health › What you use** shows them for 7, 30 or 90 days, and **Copy for a review** puts a plain-text summary on the clipboard to paste into a chat. Counts are kept for a year (schema 44: `ui_use`).

## 1.7.0 (2026-12-26)

- **Views for Window Dock's card.** When you point at Forge's button on the dock, its card can now show a view made for it instead of a picture of the window. Pick one on the dock. **Waiting for you** lists approvals, questions, epic plans, and failed tasks and slowdowns you haven't opened, with how long each has waited: yellow after an hour, red after a day, and failed tasks red. **Working now** shows each running task with its current step and how long it has worked, which ones stepped aside or wait for you, and how many are queued. **PC right now** shows CPU, RAM, the graphics card, its memory and heat as bars, each with the program using the most, plus who uses the graphics card for AI. **Graphics card, last hour** draws how busy the card was, a point a minute, under how full its memory is and who holds it.
- A view with nothing to show says so ("Nothing is waiting"), so your pick on the dock stays put. The views come from what the dock's numbers and alerts already read, and keep up to date with the window minimized or hidden.
- **Settings › Window Dock** has a switch for each view, all on at first, so the dock offers only the ones you use.
- Forge now makes the dock's `feeds` folder only when the `WindowDock` folder is already there, so a PC without the dock gets no new folder.
## 1.6.1 (2026-12-26)

- **Pause everything empties the graphics card.** Before, it unloaded only the models Forge had loaded itself. Now every Ollama model that nothing is using goes too, whoever loaded it, such as the one left open in Open WebUI. Forge looks again every 30 seconds while the pause lasts, in case an app loads one and leaves it there. A model that an app asked for in the last minute stays loaded, so a reply that is being written isn't cut off. Stepping aside for a game is unchanged: another app's model stays loaded for it.

## 1.6.0 (2026-12-25)

- **Who uses the graphics card, on the dock.** Pointing at GPU on the dock now lists the programs using the graphics card most (up to three at 1% or more) before the watts, and pointing at VRAM lists the ones holding the most graphics memory (up to three of 256 MB or more) under the total. They use the same names as CPU and RAM: Forge, Model server and the other programs. When the programs add up to at least 1 GB less than is in use, as with work in Docker or WSL, an **Unknown** line says how much.
- The lists come from Windows' own performance counters, the ones Task Manager's GPU and Dedicated GPU memory columns show, read every 3 seconds on a thread of their own and only for the card the dock's numbers are about. The percentages and the total still come from the graphics driver, and when the counters can't be read the dock shows what it did before. This PC › Live use shows the same two lists above its table of other programs.
- These are for showing only: when Forge starts work or steps aside is decided exactly as before.

## 1.5.0 (2026-12-25)

- **Pause everything.** A new control on Home, at the top of Settings › GPU sharing and in the tray's menu (**Pause everything** › For 30 minutes, 1 hour, 2 hours or Until I say) gives you the PC to yourself for a while. Nothing new starts, scheduled tasks included: they wait in the queue. Running tasks pause at the end of the step they are on, and Forge unloads its own models to free the graphics card. The apps Forge looks after (PodcastPlayer, Newsdesk, the newsletter helper and any other under Settings › GPU sharing) are asked to wait at once, with no two-hour limit. Runbooks don't start their next step. Notifications are kept in the bell but don't pop up or go to your phone.
- It ends by itself at the time you picked, or when you press **Carry on now** (Home, GPU sharing or the tray). Then paused tasks pick up where they were, queued ones start, the apps carry on at once rather than five minutes later, and one notification says how long it lasted and how many notifications came in meanwhile. **+30 min** pushes the end on, and **Until I say** drops the end time. A pause lasts through a restart of Forge, and "Hold new tasks" goes back to how you had it.

## 1.4.0 (2026-12-24)

- **Forge's numbers on a side dock.** While Forge runs, it writes a small feed file every 3 seconds to `%LOCALAPPDATA%\WindowDock\feeds\forge.json`, for a dock at the side of the screen to show: CPU, RAM, the graphics card, its memory and its heat, and which app is using the graphics card for AI now, with its model, since when, and the apps paused for it. Point at a number to see who uses the most of it.
- The numbers come from the reading This PC shows, so nothing is measured twice. They turn yellow from 90% CPU, 85% RAM, 95% graphics memory or 80 °C, and red at the strain Forge counts as a slowdown (CPU flat out, RAM or graphics memory full, 88 °C). A busy graphics card is normal, so it has no colour.
- **Alerts on the dock.** What waits for you (approvals, questions, tasks waiting for an answer, epic plans to check) stays until you deal with it, and failed tasks and slowdowns stay until you open them in Forge. Newest first, at most ten. Finished tasks, reports, updates and GPU pauses are left out.
- The file names the window's browser profile folder and the program that opens Forge, so the dock can find Forge's window or open it. It never holds a token. It is written whole and swapped in, a round the dock is reading it is skipped, and it is gone once Forge stops.

## 1.3.1 (2026-12-24)

- **Ollama stays on the graphics card.** After a restart, Ollama can update itself while Windows signs in. Forge used to see it missing half-way through and start it, and that Ollama came up without the graphics card: every model ran on the CPU, about 35 times slower, with the CPU flat out. Tasks ran into the 60-minute limit, and the PC slowed down so much that Forge kept stepping aside. Forge now waits while a program's installer (such as `OllamaSetup`) is at work.
- Forge reads what Ollama found each time it started (the "inference compute" lines in its `server.log`). If it started without the card on a PC that has one, Forge restarts the Ollama app once and tells you. If it still can't see the card, Forge tells you to restart Windows or update the graphics driver. If you told Ollama to use the CPU (`CUDA_VISIBLE_DEVICES=-1`), Forge leaves it alone.
- **Runs on the CPU are marked.** Each run on Ollama on this PC is marked as on the graphics card or on the CPU, from the times Ollama started. Earlier runs are marked too, as far back as Ollama's logs go. Runs on the CPU no longer count towards a model's speed, scores or Forge's picks. Models › Installed models shows them under the speed as **on the CPU**, as a benchmark.

## 1.3.0 (2026-12-24)

- **A suggested next ask.** After an answer, a model on this PC may write the one message it thinks is most worth sending next: a check worth making, a cost or a risk that hasn't come up, or something the answer left open. It waits in grey in the empty reply box. **Tab** (or the right arrow, or **Use it**) puts it in the box for you to change or send, typing hides it, and nothing is ever sent by itself.
- It uses a model that is loaded already, never loads one for this, and never asks a cloud model. Forge drops a suggestion that repeats something you asked, or that has a number nobody mentioned. Leave five in a row unused and it comes after every third answer only, until you use one. Turn it off in Settings › Feedback loop.
- **Mark up a picture before you send it.** Paste a picture into the ask box, a reply or Quick capture (or press **🖼 Picture**), then **Mark it up**: draw round what you mean, or press on a spot, and write a note for each number. The model gets the picture with the circles on it, and your notes as text with roughly where each mark is. The picture and your notes show in the conversation, and a press opens them large.
- **Pictures go with a reply.** Until now only Quick capture took one, and only one at a time. Now the ask box, Quick capture and the reply box take up to six, and a picture on its own is enough to send. One added while a task works reaches it at its next step, and one that comes with your answer to its question reaches the run that carries on.
- **Attached files reach every task.** A task without a role, which most asks are, can't open files, and was told that an attached PDF, Word file, email or picture "follows below" when nothing did. Forge now reads it out for the model, and shows a picture to a model that can see. A text file too long to go in whole is read out up to its first 20,000 characters or so.

## 1.2.0 (2026-12-24)

- **Worth remembering?** After a task you asked for, a model on this PC reads what you wrote and what the task's tools showed, and suggests up to three facts that would help later work, such as how you like things done. It is a separate look while the PC is quiet, so the working model isn't distracted and nothing slows down. Each suggestion shows the words it rests on. **Keep** saves it, **Change…** puts it in your own words first, and **No** drops it for good. They show on the task's page and under Library › Memory.
- Nothing is remembered until you press Keep. A suggestion has to rest on your own words, or for facts about a project, on what a tool on this PC showed: never on a web page or on what the model said. It never uses a cloud model, skips tasks kept out of memory, and stops when twelve suggestions wait for you. Turn it off in Settings › Feedback loop.
- **Notes that wait for a moment.** Write "When the design is done, remind me about the tests" on Home, and Forge keeps the note and shows it under **Needs you** when that moment comes, with a notification. The moment can be a task or an epic finishing, a time ("tomorrow at 9am"), the next time you ask for something in that project, or something in your own words. Your own words are compared with work that finishes in the project, by title first and then by a model on this PC while it is quiet.
- A note only ever reminds you. **Ask Forge about it** puts it in the ask box, **Later…** picks another moment, **Not yet** keeps waiting when Forge took other work for the moment you meant, and **Done** ticks it off. Notes still waiting are listed under **Coming up**.
- **Remind me when this finishes** is on the page of every task and epic still under way, and a model can keep a note for you when you ask for one in a task (its new `remind_me` tool).

## 1.1.0 (2026-12-24)

- **Done means shown.** When a model says it is finished, Forge now looks at the result itself. What is wrong goes back to the model while it still has the work in mind; what is left shows on the task page under **What Forge looked at itself**, and in the walkthrough.
- **Checked sources.** Every quotation of six words or more is looked for in what the task read, whatever its quote marks and line breaks, and in pieces when it is cut with "…". Each link is matched to the pages the task opened. A quotation that isn't there, or a link that came up nowhere, goes back to the model once: copy the exact words or drop the quote marks, open the page or leave the link out. A link that came up in a search but was never opened is listed as such.
- **Web page check.** When a task built or changed a web page, Forge opens it in its own browser at a phone's and a desktop's width, light and dark. It reports script and console errors, missing files, an empty page, a page that runs off the side of a phone, a missing viewport tag, and text too close in colour to what is behind it. If the page's own server doesn't answer, or its scripts fail, the step isn't done. Only files in the task's folder and pages on this PC's own address that the task opened itself are looked at.
- **Documents read back.** Forge reads a Word, Excel, PowerPoint, PDF, Markdown, text or CSV file the task wrote from the file itself. A model in a fresh conversation compares it with what you asked, without seeing what the working model said about it. Something missing goes back once. A project's own text files, such as a README changed alongside code, are left alone unless you asked for them by name.
- **A safety check that can't be talked round.** The check model now sees what you asked in your own words and the action, and no longer the working model's reasons, which a web page could have shaped. It is told when a step was written by a model rather than you, and never sees the text an outside event brought in. If it is set but gives no answer, commands that change files or run Python ask you. Commands that only read, that you always allow, or that stay in an epic's own container still go ahead.
- If the model server drops out just as Forge asks for a fix, the finished answer stands, with what Forge saw listed under it.
- The three checks can be turned off in Settings › Feedback loop. Planning, bench and trial runs are left as they were, so bench rounds stay comparable.

## 1.0.1 (2026-12-23)

- **Windowed games count.** A game played in a window that leaves a big graphics card mostly idle (League of Legends on a 5090, say) wasn't counted on This PC › Games. A program run from a game library folder (Steam, Riot Games, Epic Games, Xbox, GOG, EA, Ubisoft, or any folder called Games) now counts however busy the card is. Launchers, such as the Riot Client and the League client, don't.

## 1.0.0 (2026-12-23)

- **This PC becomes the place to keep your PC healthy and your games fast.** It opens on a new **Overview**: a checkup every six hours of the settings that quietly hold a PC back, with what to press for each. It checks your main screen runs at its top refresh rate, the power plan, memory running below its rated speed (or at the plain DDR5 default, which usually means XMP or EXPO is off), Game Mode, hardware-accelerated GPU scheduling, background game recording, how long since a restart, TRIM for SSDs, event logs too small to keep history, how many apps start with Windows, an old graphics driver, Resizable BAR, the graphics card's PCIe link, heat and power brakes, drives nearly full, programs that crash over and over (with the missing .NET runtime named, when that's why), and programs holding thousands of connections. **Open** goes to the Windows page; **Fix** runs one command, shown first, and Windows asks you to OK it. Nothing changes without your press, and **Ignore** hides one for good.
- **Games**: each game you play gets a report card from PresentMon's frame times: hours played, frames a second, the 1% low, hitches an hour and a line per session. When a game gets slower, Forge lists what changed on the PC just before. **Game time** steps Forge aside while you play and can also unload every model in Ollama, pause OneDrive and pause Docker containers that use the GPU, putting everything back a minute after.
- **Hardware**: the graphics card's clocks, power, fans, PCIe link and Resizable BAR, and what held it back today and this week (power limit, heat, a power brake). Drives with Windows' health, and wear, temperature, errors and hours once you allow a small daily drive check. Ping and jitter (every ten seconds while you play) and the programs holding the most connections.
- **Changes**: a timeline of drivers, Windows updates, programs installed, updated or removed, start-up apps and the BIOS, lined up against each game's frame rate and your models' tokens a second. A short **speed test** of the CPU, memory and disk runs about once a month while you're away, so a slow drift shows.
- **The menu is tidier.** Terminal, History, Containers, Environments and Programs move to Code. Forge's own health moves to Settings › Forge health. The This PC link shows how many things are worth fixing, and Home's This PC box has a PC health line.

## 0.99.0 (2026-12-22)

- **Forge notices when your PC slows down for you, and does something about it.** A new page, This PC › Slowdowns, records two kinds, only while you're at the PC: **stutters and freezes** in the program in front, and **strain**, meaning the CPU flat out, RAM or the GPU's memory nearly full, or a GPU hot enough to slow itself down. Each one says what was busy at the time: Forge's own model work, apps Forge looks after (the newsletter helper, Newsdesk, PodcastPlayer), and the busiest other programs by CPU, RAM, GPU memory and disk.
- **Stutters come from frame times.** Forge reads them with PresentMon, Intel's free, open-source frame timer. **Get PresentMon** downloads it once. **Allow** adds your account to Windows' Performance Log Users group, so it never needs administrator rights; Windows asks you to OK it, and it counts after you sign out and back in once. A low frame rate alone isn't a stutter: a still desktop or a paused video draws few frames, and that's fine. Forge looks for frames that take far longer than the ones around them in a program that was drawing smoothly.
- **Forge reacts.** When its own work was part of a slowdown, Forge steps aside and unloads its models for 10 minutes. When an app it looks after was at work, Forge pauses that app straight away rather than waiting two minutes. Afterwards it counts the hitches that still came, so each slowdown shows whether stepping aside **helped**. A program that keeps slowing down while Forge works gets an **Always step aside for** button. You can choose **Only tell me** or **Just keep a record** instead. Notifications pop up only when Forge did something.
- **How each program draws now**: frames a second, the 1% low and hitches in the last minute, for the programs drawing right now.

## 0.98.2 (2026-12-22)

- **Hiding to the tray works again.** Edge names Forge's window "Forge - [Guest]", and the tray icon looked for exactly "Forge", so it never knew its own window. Minimizing to the tray or the mini view did nothing, each click on the icon opened another window, and the mini view's buttons to open a page or hide didn't work.
- **An update no longer strands a hidden window.** The tray icon that starts after an update picks up a window the old one had hidden, so a click brings it back.

## 0.98.1 (2026-12-22)

- **What you type in the code editor is always saved.** Text typed while a save was on its way could stay unsaved, and typing then opening another folder straight away lost the last second or so. Closing a file that can't be saved (it changed on disk, say) now asks first. A double click no longer opens a file twice.
- **A stopped epic stays stopped.** A plan or final check that finished after you pressed Stop could start the epic again or mark it done. Going back a step during the final check now sets that check aside.
- **A paused epic starts nothing.** Answering a step's question or pressing Run on it started the step anyway. Now it waits, and says why.
- **Resuming an epic its budget paused answers the budget card.** The card used to stay and say the epic was paused. Resume now means the same as Carry on.
- **Epics retry and re-plan when they should.** A step you send back gets its one retry again. A research pair's failed turn no longer makes the whole epic re-plan. A planned step whose "after" is null or names no real step waits for the step before it, rather than starting beside it.
- **Research pairs read "Complete: 87.5%" as 88%, not 5%.** Go more rounds now tries again after a turn that failed or was cancelled; before, it stopped straight away.
- **Memory keeps project facts in their project.** Merging facts in a tidy-up made the result visible to every project. Facts that start with letters such as ā or é can be saved. An address such as localhost:11434 is no longer taken for a missing model.
- **Your picks stay put.** On an epic's page and the ask box, models you ticked, where it works and each step's freedom went back to how they were within seconds while a task ran. Updates now wait until you save, as they do for text.
- **Switches say what they did.** Several switches in Settings, the bench and the pair settings showed the opposite, or the old value, when you changed them.
- **Tray icon.** Closing it brings back windows hidden to the tray, which used to stay hidden. Its menu keeps working while you snip; after Esc it could be stuck for up to 90 seconds.
- **TASKS.md import** reads lines that end in two spaces as steps of their own, and saving a schedule keeps its end date exactly.

## 0.98.0 (2026-12-22)

- **Fewer tool calls fail.** The calculator takes `**` for powers and `round(x, 2)` for decimal places, the two ways models wrote sums that all failed before. A web address given to read_file or read_document goes to web_fetch, and web_fetch reads a PDF, Word, Excel or PowerPoint address for you (saved in the task folder, up to 50 MB). A site that turns Forge away (403) is tried again as a browser, then in the browser Forge drives, before the model is told to use another source.
- **Long outputs stay readable.** A code-mode script (run_script) used to remove the task's whole `.forge` folder when it finished, taking the kept copies of long outputs with it, so later reads of `.forge/output/...` failed. Scripts now use a folder of their own.
- **Forge puts small slips right instead of failing the call.** A tool called by another tool kit's name (grep, glob, edit, bash...) runs the matching Forge tool; a list sent as text (often with a brace missing) is read as a list; an argument under a near name (`why` for `query`) is used; request_tool without a name gets one, so the wish isn't lost. The model is told what was put right, and Health counts it.
- **Your say over which tools tasks get.** In This PC › Health › Tools, each tool has **Offer**: Auto (the task's words decide), Always offer, or Never offer. **Pin tools** gives a project or schedule its tools from the start, such as web_search for a morning news schedule. check_back_later and look_at now need words about waiting or a picture file, so debates no longer get them.
- **A clearer tool table.** Pick the last 7 days, 30 days or **Since this version**. Errors count the same error in one run once. Each tool shows its most common error with a task that hit it, when the last error was and in which version, a **Some fail** level for more than one call in five, and for tools offered but not used, the words that brought them in. Made-up names get their own list, and **Tools tasks wished for** lists what request_tool asked for. Copy for Claude carries the most common and last errors too.

## 0.97.0 (2026-12-22)

- **Helpers inside a run.** Tasks get a new tool, `look_into`: they hand a question to a helper with a fresh, empty context window. The helper reads files, searches and fetches pages with the task's own reading tools, then gives back a short report with where each fact came from, and the task carries on with its window clear. It is aimed at small local models, which do worse as their window fills with search results. A helper can only read. Each thing it does goes through the task's permissions, and anything that would need your OK is skipped and noted in its report. Helpers can't start helpers of their own.
- **Pick the helper's model per kind of work.** Settings › General › Helpers has one choice for every kind of work, and one for each kind (coding, research, writing and so on). Use the task's own model, a small fast one, or one on your other PC so the helper runs beside the task. Cloud models are never helpers.
- **Helpers show as folded steps.** Under a step that asked a helper, **How the helper looked** gives its model, tool calls, time and tokens, with what each call found. **Its report** shows what came back. The helper's tokens count to the task.

## 0.96.0 (2026-12-22)

- **Connect your other AI tools in one press.** Settings › Other AI tools finds Claude Code, Claude Desktop, Gemini CLI, Codex and Cursor on this PC and adds Forge to each as an MCP server, so they can hand Forge jobs for your local models and run your saved tools. Forge copies each settings file to its data folder (connect-backups) before changing it, and **Disconnect** takes out only what Forge added.
- **House rules for every tool.** Your rules, and the facts you marked shared about how you like to work, now reach every tool that starts a session with Forge connected, so Claude Code and the rest work your way too. A new `forge_house_rules` tool reads them again. One switch turns this off, another leaves out the facts; private and this-PC-only facts never go.
- **Outside tools say when they need you.** A connected Claude Code reports working, waiting for you and done through hooks Forge adds, and any script can with `forge outside waiting --tool "Backup" --note "Plug in the drive"`. A tool that waits shows on Home under Needs you, lights the tray dot and sends a notification; working ones show under Working now.
- **The Terminal panel stays out of the way.** Every page now starts with it as a thin bar. It opens by itself only on the page of the task whose command waits for you; elsewhere the bar lights up (and Home lists it under Needs you). Pick "Opens on any page" in its header for the old way.
- **A sign when page updates pause.** Text you haven't sent in a box holds the page's updates so it isn't wiped. After a few seconds a small sign now says so, with **Update anyway**.
- **A calmer ask box.** Important, Sharpen my ask, attach a clip, Save for later and Teach me the terms moved under **More**, which remembers being open and opens by itself when one of them is on. The kind of ask, speak and Start stay in sight.
- **Files attached together make one message** in a task's conversation, listing them all, instead of a bubble each.
- **Ended today keeps its size.** Activity shows the last 10 with **Show all**, and counts tasks of the project you are in correctly (the list used to be cut at 12 before the project filter, so other projects' tasks could hide yours).

## 0.95.4 (2026-12-22)

- **A program a task wrote can no longer slip past approval.** In cmd.exe a `git.bat` or `findstr.cmd` in the folder runs ahead of the real program, so a task could write one and then run `git status`, which goes ahead without asking as a read-only command. Forge now asks whenever a command names a program that is a file in the task's folder (or a folder the command `cd`s into), whatever rule would have let it through.
- **Windows events name services with accented letters right.** A service name with letters such as İ came out cut in the wrong place (and some could have stopped the events look). The same slip is fixed in reading an *In short:* line in Reports.
- **A huge "in … days" no longer breaks run later.** A start time more than a year ahead, or in the past, now gets a plain message instead of crashing the request.

## 0.95.3 (2026-12-21)

- **No more stray 0 beside Update now.** Settings › Updates showed a lone "0" next to the Update now button when no task was working. The same slip could put a "0" under an epic's *Let it read other folders or drives*. Both are fixed, and a check now stops a count of 0 being shown as text again.

## 0.95.2 (2026-12-21)

- **A schedule a task makes now runs like that task.** Before, a schedule kept only the ask: each run lost the task's role (so it could not run commands) and its folder (so it worked in an empty folder of its own). A weekly disk check made by a coder task in D:\HDSpaceReview got "running commands is off for this task" and could not find its script. Schedules now keep the role and the folder (when it's one of yours, not one Forge made), and every run starts there.
- **Schedules made before this are put right on their next run**, from the task that made them, when that task is still there.
- **Where it works card on each schedule's page:** the folder its runs work in and why, whether they can run commands, and a box to give it a folder or clear it.

## 0.95.1 (2026-12-21)

- **The mini view comes back when you close Forge's window.** With *Hide it to the tray and show the mini view* picked, closing the window (after opening it from the mini view, the tray or the Start menu) now brings the mini view back in its corner, as minimizing does. Its **Hide** button still closes everything.
- **More ways to set up the mini view.** Settings › General › When you minimize Forge now has **Graph size** (small, medium, large), **Width** (narrow, normal, wide), how far back the graphs go (5, 10 or 30 minutes, or the last hour) and how many **latest results** it lists (none to 5). An open mini view changes size within a few seconds of a change.

## 0.95.0 (2026-12-21)

- **Settings › GPU sharing: one order you set, so every GPU user gets a fair go.** Who goes first is now one list, top first: You (always), then Forge's tasks and each app Forge can pause, moved up or down with arrows. Forge's tasks step aside for apps above them; apps below them finish the step they are on and wait while Forge's tasks run.
- **Apps take turns with each other too.** When two apps Forge looks after are both at work for 30 seconds, the one lower in your order finishes its step and waits, and carries on a minute after the higher one stops. Nobody waits longer than the most you set (2 hours) in one go: then it gets its turn (30 minutes) with nobody holding it. **Never pause it** keeps an app running whatever happens.
- **Fair go table.** For each one in your order, over the last 7 days: time on the GPU, time spent waiting for others, the longest wait and time paused for you, with a bar to compare them.
- Sharing limits gains how long two apps must both be at work before one is asked to wait (`clash_secs` under `[ai_use.pause]`).

## 0.94.1 (2026-12-21)

- **Windows events now reads the logs.** Windows refused Forge's filter for being too long (it says "This operator is unsupported", which hides the real reason), so 0.94.0 read nothing. The filter is shorter now, and a test keeps it under Windows' limit.
- **The page says when it can't read.** Instead of "All calm" with nothing read, it says the logs haven't been read yet, that the first look is reading now (with how many events so far), or that Windows refused, with Windows' own words. Read errors also go to forged.log.
- **A long first look keeps its place.** Forge saves where it is in each log after every batch of 500 events, so a first look that's stopped part way carries on instead of starting over. Keeping a flood of events is quicker too.

## 0.94.0 (2026-12-21)

- **This PC › Windows events: the Windows event logs in plain words.** Forge reads the System, Programs, Defender, Windows Update, start-up and Setup logs every five minutes and sums them up: a verdict at the top (all calm, worth a look, or needs your attention), each part of the PC (crashes and restarts, graphics card, disks, hardware and heat, programs, services, updates, security, network) with its count against the time before, and a chart of problems a day over 7 days, 30 days, 90 days or a year.
- **Each kind of event says what it means and what to do.** Driver resets, blue screens, unclean restarts, bad disk blocks, file system damage, hardware errors, low memory, ports running out, programs and services that crash, failed updates, Defender finds and more. Repeats close together count once, and a program that fills the log (a **flood**) shows as one line with its count, so it doesn't bury everything else. Each kind shows **New**, **Rising**, **Falling** or **Steady**, and **Gone quiet** lists what stopped happening.
- **Ask about this** starts a task with the events so a model can look up anything Forge has no words for yet. **Hide this kind** moves it to **Hidden as routine**, where Windows' everyday noise (DCOM warnings, licensing checks and the like) already sits.
- **Trends outlast Windows.** Forge keeps a year of events in its own store, so history stays when a full log overwrites its oldest events. **Where Forge reads** shows each log's state: reading, full and overwriting, switched off, or needing admin.
- **A notification when something needs you**, such as a blue screen, a disk with bad blocks or Defender finding a threat. Quiet them from the bell like any other kind.

## 0.93.0 (2026-12-21)

- **Choose what minimizing Forge does.** Settings › General › Window › **When you minimize Forge**: *Keep it in the taskbar* (as before), *Hide it to the tray* (the window leaves the taskbar; click the Forge icon in the tray to bring it back), or *Hide it to the tray and show the mini view*.
- **The mini view.** A small window in a corner of the screen with the graphs you tick (GPU busy, VRAM, GPU power, CPU, RAM, network, over the last 10 minutes), what is running, what waits for you, the latest results and a small ask box. Click anything on it to bring Forge back on that page; **Hide** closes it too and leaves Forge in the tray. Pick the corner and whether it stays above other windows. The tray icon's menu has **Show the mini view** whatever you pick, and so does the settings card.

## 0.92.2 (2026-12-19)

- **Forge looks after apps it finds without being asked.** An app with a `gpu-state.json` in its own folder under `%LOCALAPPDATA%` (PodcastPlayer, Newsdesk, the newsletter helper) used to wait under **Found on this PC** until you pressed Add, so Forge never paused it. Now Forge adds it by itself as *App goes first*: it is paused during games and renders, and Forge's tasks step aside while it works. A notice says so, and you can change who goes first or remove it under Settings › GPU sharing. An app you remove isn't added again.
- **Stepping aside names the app.** When a busy GPU or VRAM is the work of an app Forge looks after, Forge says so ("PodcastPlayer is at work with large-v3-turbo (whisper)") instead of "other programs hold 4.8 GB of VRAM".
- **AI use counts work Ollama can't see.** PodcastPlayer's Whisper runs inside the app, so it never showed in This PC › AI use. Its busy time from gpu-state.json now counts under its own name, with the GPU's power, in pieces of up to 10 minutes so a long run shows while it goes on.
- **"python.exe" gets its app's name.** An app that gives its process id in gpu-state.json (Newsdesk, the newsletter helper) is named by it when it calls Ollama, including from a child process, rather than shown as python.exe. Its runs before this update keep the old name.

## 0.92.1 (2026-12-19)

- **Settings › Updates shows every earlier update, with its date.** Below What's new for the version you have, **Earlier updates** lists each version before it, newest first, with the day it came out and its headlines. Open one to read all it changed. The latest 15 show, and **Show older versions** brings the rest. Each heading in the changelog now carries its date, so the GitHub release notes have it too.

## 0.92.0 (2026-12-19)

- **Settings › GPU sharing: every decision about the graphics card in one place.** Forge decides every 2 seconds whether its own tasks step aside and whether apps that can wait should pause. The new tab shows it all so you can check each decision was the right one:
  - **Right now**: you, Forge's tasks and each app, each with what it is doing and why. **Why** opens every check Forge makes, as the reading now against its limit, with the ones that are met marked.
  - **Who goes first**: you always come first (games, renders, InvokeAI images, your step-aside list). For each app, pick **App goes first** (as before: Forge steps aside while it works), **Forge goes first** or **Never pause it**. With Forge goes first, while Forge's tasks run the app finishes the step it is on (`"now": false`), then waits and frees its VRAM. It carries on a minute after they finish. It never waits longer than 2 hours in one go, then gets a 30-minute turn, and **Let it run now** gives it one at once. Forge doesn't step aside for the step a held app is finishing.
  - **Decisions**: a 24-hour or 7-day timeline with a lane for Forge's tasks, Forge stepping aside and each app (its model work, its pauses, its waits for Forge), and a list of every decision with its reason and length. It also lists the near misses: heavy use that stopped before it was long enough to pause anything.
  - **Worth a look**: what the last week says. Examples: time lost stepping aside for a few GB of VRAM that is likely just the desktop and a browser, many short stretches of stepping aside, an app Forge kept waiting for, or apps found on the PC but not added. Each comes with a one-press change.
  - **Sharing limits**: the limits behind each decision, changeable here, with forge.toml's value shown beside any you change and a button to go back. This adds how long a busy GPU, VRAM or another app's model call must keep up before Forge steps aside (20 seconds, as before).
- **Apps are found by their files.** A folder in `%LOCALAPPDATA%` with a `gpu-state.json` shows under **Found on this PC** with an Add button. Apps whose state file uses `app` and `engine` (a podcast player running Whisper, say) show their version and what they run.

## 0.91.2 (2026-12-19)

- **Forge no longer starts its own Ollama ahead of the Ollama app after a restart.** With Ollama on This PC › Programs, Forge looked 15 seconds after it started and, not seeing Ollama yet, ran a bare `ollama serve`. That can beat the Ollama app, which starts at sign-in and passes on its settings: where your models are kept, who may connect, the context length. A server without them can see few or none of your models, or be unreachable to other apps such as a newsletter helper. Now, for the first 3 minutes after Windows starts, Forge leaves programs to start by themselves and only then starts the ones still missing. When it does start Ollama on Windows, it starts the Ollama app, not a bare server.
- **"Ollama is missing your models" in plain words.** When Ollama lists far fewer models than it had in the last two weeks and none can take a task, the task says which are missing and what to do (quit Ollama from its tray icon and start it again). It tries again for 20 minutes first, and the message goes to forged.log as well.

## 0.91.1 (2026-12-19)

- **Scheduled tasks don't stop for you after a restart.** After Windows restarted, three scheduled tasks in a row stopped at once with "Forge couldn't pick a model for this task" and sat waiting for hours, although models were installed. Now, when models are installed but none can take a task right now, it stays queued and Forge tries again for up to 20 minutes, while Ollama, the GPU and the rest of the PC settle. If still nothing fits, it uses the model that did that schedule's last run, and only asks you when there is none. The waiting line and forged.log now say why each model was left out, so the cause can be found next time.
- **Forge starts Docker Desktop when it starts.** If Docker Desktop is installed but not running when Forge starts (it doesn't always start itself after a restart), Forge starts it, so scheduled tasks and programs kept running in containers find it ready. Turn it off under This PC › Containers. Forge also waits up to 6 minutes for Docker to answer (it can be slow just after Windows starts), starts it once when several tasks need it together, and checks both Program Files folders for it.
- **A task whose container won't start tries again.** Rather than stopping to wait for you at once, it tries again 5 minutes later, up to 3 times, then asks with the plain steps. A folder Docker can't see still asks straight away, since waiting won't fix it.

## 0.91.0 (2026-12-18)

- **Apps that run models on a timer pause while you game.** An app that runs local models by itself (a helper that checks for news every hour, say) can now be paused by Forge while something else needs the GPU: a game, a render, a program on your step-aside list, or InvokeAI making images. Forge waits until that has kept up for 2 minutes, so a moment's spike, a full-screen video or another app's model work never pauses anything. The app stops its model call, unloads its models to free the VRAM, and carries on 5 minutes after the heavy use ends. Add the app under This PC › AI use › **Pause apps while the GPU is busy** with the folder where it keeps `gpu-state.json`; the card shows whether it is at work, idle or paused and why, and the pauses of the last week. Forge asks through a small `gpu-pause.json` file that ends by itself 20 minutes after Forge last renewed it, so a pause is never left behind if Forge stops, and it never removes a pause another program asked for. Times and sizes are under `[ai_use.pause]` in forge.toml.

## 0.90.0 (2026-12-18)

- **Click to change.** Code › Preview shows a page served on this PC, such as your project's dev server, in Forge's own browser. It lists what is running on the usual dev ports and on each recent task's own port. **Use** clicks through the page like a mouse. **Pick a part** turns a click into "this bit": Forge shows the part's tag, text, main styles and HTML, and a picture of the page with it outlined in orange. Say what should change, pick the project, and **Start a task**: the task gets your words, the part's details and the picture, and looks at the page again when it is done. Preview only opens pages on this PC (localhost), and closes after 10 minutes unused.
- **Race it.** On a task in a git project, **Race it…** (next to Continue with another) gives the same ask to one to three more workers: other models, or a coding agent such as Claude Code. Each works in a folder and branch of its own, so their changes never touch. The task's **Race** card lists every attempt with what it changed. **Compare** opens any racer's files side by side with the first task's, and **Keep this one** merges the one you like and throws the other attempts away. Racers on this PC take turns on its GPU; one set to the 2080 PC or the cloud runs at the same time.

## 0.89.0 (2026-12-18)

- **Claude Code, Codex and Gemini CLI can do a task's work.** Tasks that may run commands could already hand a job to aider or opencode; Forge now also finds Claude Code, Codex and Gemini CLI on this PC and offers them. Each runs in the task's own folder, may only edit files (it can't run commands of its own), and uses your own sign-in and plan for that tool. Settings › Tools inside tasks lists the ones found.
- **Continue with another.** On a task's answer, **Continue with another…** (next to Try another model) hands the task to a different model or to one of those coding agents. It carries on as a new task in the same folder and on the same branch, so nothing done so far is lost, and it gets your first ask, where the last attempt got to (or the error it ended with), your replies, and why you handed it over. The old task says where the work went. For when a model gets stuck going round in circles.
- **Pull request checks and Merge on GitHub.** After **Open a pull request**, the task's Changes show a Pull request card: each of GitHub's checks with a tick, a cross or "running", looking again every 30 seconds while they run. **Merge on GitHub** squash-merges it once the checks pass and GitHub sees no conflict. It uses your `github` token if one is kept, else the GitHub CLI's own sign-in.
- **A setup script for each project.** Project settings have a **Setup script**, run in each task's new folder before the model starts: install packages, copy a `.env`, set its port. It gets `FORGE_TASK_ID`, `FORGE_TASK_PATH`, `FORGE_REPO_PATH`, `FORGE_BRANCH` and `FORGE_PORT` (a port just for that task, so two tasks' dev servers don't clash). If it fails, the task still runs and is told what went wrong.
- **A chime and a dot when something needs you.** The tray icon gets an orange dot while a task, an approval or an epic plan waits for you, and its tooltip counts them. The window can play a chime: two rising notes when something waits for you, one when work is done (Settings › Notifications; off by default while the tray's own Windows notifications make a sound).

## 0.88.2 (2026-12-17)

- **Your year shows again.** The year calendar on Tasks › Activity said "Couldn't load the year." every time since it came in (0.55): its query asked for a column the tasks table doesn't have. It now names each run's project properly, and its line reads "14 runs on 3 days" rather than "on 1 days".
- **Forge's own faults aren't hidden as "not found".** A mistake in one of Forge's own queries came back to the window as "not found", so a broken card just looked empty. Such faults are now a server fault, and each one is written to forged.log with the query that failed, so they get seen and fixed.
- **Timed tools and runbooks wait while Forge steps aside.** A saved tool or runbook on a timetable started even while Forge was stepping aside for a game, a render or another app using the GPU. What is due now waits, and runs once Forge is back.
- **Phones get a short header.** On a phone the sidebar's meters, the project label and tall Search and bell buttons took half the screen, and the Terminal panel opened over the other half. The header is now a few short rows, and on a phone the panel only lights its bar when a command waits for you (Show opens it; the panel's own setting still wins). The Tasks list no longer runs off the side of a phone.
- **Opening a shell in a stopped epic container can't stall Forge.** Starting the container waited on Docker without a limit, holding up other requests if Docker hung; it now waits at most a minute.

## 0.88.1 (2026-12-17)

- **The caret stays where you type.** The page refreshes itself every couple of seconds, and each refresh threw the caret in the ask box (and any other box that keeps its text) to the end, so an edit in the middle of your words jumped away. Forge now puts the caret, any selected text and the box's scroll back where they were.
- **Typing isn't interrupted.** While you type (and for 8 seconds after), and while Windows is still composing a character such as an emoji, the page waits to refresh, so Ctrl+Z keeps working and nothing breaks a word half made.
- **Half-written edits aren't wiped.** Boxes opened with a button, such as Edit and branch, Start over clean, a comment on a diff line, Teach me the terms, an epic's "What should be different?" and its read-only drives, vanished with your text at the next refresh once you clicked elsewhere. The page now waits while one of them holds text you haven't sent.

## 0.88.0 (2026-12-17)

- **Sharpen my ask.** ✨ Sharpen under the ask box has a local model rewrite your ask in the words people in that field use ("make it look like real life" becomes "realistic global illumination"), keeping your meaning and adding no new requirements. Each word it brought in is listed with what it means and which of your words it stands for. **Use this** puts it in the box; **Keep mine** leaves yours.
- **Teach me the terms.** From a Sharpen, or **Teach me the terms…** under the ask box: the ten or so words professionals use for a subject, each with a one-line meaning. **Keep for this project** saves them as a project fact in Memory, so later Sharpens and every task in the project use them. Keeping the same subject again replaces the list.
- **Show it with a clip.** 🎬 Clip on the ask box adds a screen recording (Win+Shift+R) or a phone video to the task. When it runs, Forge takes still frames spread over the clip plus one just after each thing you said, and gives the model the frames with what you said and when, so "this bit feels wrong" points at a moment. A model that can see gets the frames as pictures; for others the vision model on this PC describes them first. Frames need ffmpeg: Settings › Reading files › Clips sets it up once on Windows. What you said needs speech to text, as for any recording.
- **Start over clean.** On a finished task, **Start over clean** (next to Edit and branch) throws the attempt away: its branch is deleted, or the files it changed in a folder without git are put back. The attempt goes in the bin for 30 days, and your first ask runs again as a fresh task with its pictures and clips and what you didn't like. An epic's step uses Go back on the epic's page instead.
- **Guardrails.** A linter, a type check and tests for a project's or epic's folder, so tools catch mistakes instead of arguments in chat. Forge writes one file, `.forge/guardrails.py`, which checks whatever code is there each time: Python with ruff, ty and pytest (a compile of every file while there are no tests), Rust with cargo clippy and cargo test, JavaScript and TypeScript with tsc and the project's own lint and test scripts. A tool that isn't installed where it runs is skipped, never failed. The kit is the folder's check unless the project has its own; a step is done only when it passes. Set it up from **Guardrails** in a project's settings or on an epic's page; a new epic's folder gets it when you tick **Set up guardrails for code** (on by default; a folder that is a git repository is left for you to set up from its page, where the file is committed).

## 0.87.0 (2026-12-17)

- **What it did, in plain words.** Under each answer one line says what the model did ("Searched the web, read 4 pages, ran 2 commands"). Open it for a row per step with what it acted on and links; Deep also shows what it was thinking. While a task works, the line under its reply says what it is doing now ("Reading 3 pages…").
- **Read an answer as a page.** **Read** under any answer opens it as a clean page: your question at the top, a **Summarise** button (a local model writes two or three sentences), and Aa for White, Sepia, Grey or Black, serif, sans or mono, and size. One page colour is kept for light mode and one for dark.
- **Snip and ask.** Ctrl+Alt+S (or **Snip and ask** on the tray icon's menu) starts Windows' snipping: drag a box, and Quick capture opens with the picture. Ask about it and it goes with the task; a model that can see reads it, and for others Forge reads its text first. Pasting a picture into Quick capture works too.
- **Thinking level.** Pick Off, Low, Medium or High on the ask box, in Quick capture, beside a quick answer's model, or on a task page (from its next run). Off answers fastest; gpt-oss gets the level itself, and other thinking models are told how long to think. Unset, Forge decides as before.
- **Context ring.** A task page shows how full the model's memory is (now while it runs, else at the end of its last run), and so does the quick chat: amber from 60%, red from 75%, where Forge folds older steps. Hover for the numbers.
- **Reply with quote.** Select words in an answer and press **Reply with quote** to put them in the reply box, next to **Comment**.
- **Open WebUI check.** With an Open WebUI admin key saved (`forge secrets set openwebui`), Noticed checks each night whether Open WebUI's built-in tools let your models write tools that run on its server or change models' settings (on by default). **Turn off** saves a copy of every model's settings, then turns them off where a model never set them; it never changes a switch you set. **Undo the last Turn off** is on the Noticed page, with the Open WebUI address.

## 0.86.0 (2026-12-16)

- **Bring in old chats.** Library › Old chats brings in what you asked other chat apps: Open WebUI running in Docker on this PC (one button, Forge reads a copy of its chat database and deletes the copy), ChatGPT's or Claude's export zip, an Open WebUI chat export or its webui.db. A chat brought in twice is kept once.
- **Sorted into projects.** Each chat goes in the project it is about when Forge is sure, otherwise Not sorted yet. Move one with its project list, open it to read it, or remove it from Forge (your original is not touched).
- **Tasks can read them.** A task gets the two old chats in its project closest to its ask, shown as **Old chat** in its sources. Old chats stay on this PC: cloud models never see them.
- **Facts from a chat.** **Suggest facts** has a local model read one chat and suggest up to 5 facts for Memory, which wait for your OK.

## 0.85.0 (2026-12-16)

- **Pick several tasks.** On the Tasks list, tick tasks or Ctrl+click them (Shift+click picks a run). Then **Move to…** another project, or **Bin** (Del). Esc clears.
- **A bin for tasks.** Any single task can now go: from the list, or **Bin** on its page. It leaves every list and the queue, **Ctrl+Z** brings back the last ones you binned, and Tasks › Tidy up › **Bin** keeps them 30 days with **Bring back**. After that a task is deleted for good (its files stay). Running tasks, an epic's steps and parts of a bigger task can't be binned.
- **Comment on part of an answer.** Highlight words in an answer and press **Comment**. Send it as your reply (quoting that part), save it as a memory fact for the project, or add it to the project summary.
- **Task toolbar.** **Export** saves the conversation as a Markdown file. **Add to project summary** puts one line under What's been learned. **Bin** is there too.

## 0.84.0 (2026-12-16)

- **Notes on your code.** On the Code page, select a line, press Ctrl+K, write a note and press **Note**. It shows under the line, moves with the line as you edit, and Forge finds its line again when a task or another program changes the file. **Edit** or **Done** on each note.
- **Models read your notes.** A Ctrl+K ask about lines near a note is given the note, and every task in the project gets the open notes in its brief (as "Notes on the code").
- **Fix my notes.** One button starts a task in the folder's project that works through every note in the file that no task is on yet. Each note then shows its task and how it is going.
- **Project notes beside the code.** In Deep view the Code page's side panel shows the project summary's Key facts, the notes in the file and **Asks about this file**: your Ctrl+K asks, newest first, with the answer and whether you kept or undid the change.

## 0.83.0 (2026-12-16)

- **Projects sit in groups.** The Tasks page has your projects down the side, in groups such as Coding or Research, with how many tasks each has and how many wait for you. Press one to see its tasks. **By project** lists every task under its project, in group order; **By time** is the newest-first list as before. Forge picks a group for a project when it first writes its summary; change it on the project's Home or in its settings.
- **A living summary for each project.** Each project's Home has a short summary: Key facts, What's been learned and Open questions. A local model rewrites it after work in the project finishes, when the project's git history or docs packs change, and only while the PC is quiet. Every task in the project reads it first, before memory facts and past tasks. **Edit** it yourself (Forge keeps your lines next time), **Update now**, or turn it off in Project settings. Summaries stay on this PC and are never sent to a cloud model.
- **Forge guesses the project.** Under the ask box on Home (with All projects picked), Forge shows which project your ask belongs to, from the projects' names, summaries and past tasks, with one press to pick another. If it isn't sure the ask goes to **Not sorted yet**.
- **Not sorted yet.** Under Tidy up on the Tasks page: asks Forge couldn't place, each with where Forge would put it now, and **Move the N Forge is sure of**.

## 0.79.0 (2026-12-16)

- **Shells keep running when Forge restarts.** Your shells in the Terminal panel, the Code page's runs and its Python prompt now each run under a small keeper of their own. An update, a crash or Quit and start again no longer stops them: Forge picks them up when it starts, with what they printed meanwhile, and the panel says "Kept running while Forge restarted". A run that ended while Forge was stopped still shows, with its last output and exit code.
- **The Python prompt keeps its variables.** After a restart the Code page finds the prompt it started, so cells go to the same prompt and Variables shows what it holds.
- **Tasks hear what a restart stopped.** A task's own commands still end when Forge restarts; the task is now told which of its background commands were stopped, so it can start them again.
- **Programs that come back.** This PC › Programs: tick Ollama, Open WebUI, a helper script or any container, and Forge starts it again when it stops, or when Forge starts after a reboot and it isn't running. One that stops 3 times in 10 minutes is left alone with its last output kept, with **Ask a model why** and **Try again**. Never while Forge steps aside for a game or a render.

## 0.78.0 (2026-12-16)

- **Themes and text size.** Deep view › Look on the Code page: Forge's own colours (light or dark, as the window is), Paper, Night or High contrast, and the text size from 12 to 20 px. Kept in this window.
- **Focus.** Ctrl+Shift+Enter (or the **Focus** button) hides everything but the code and Run: no sidebar, file list, tabs, side panel or Terminal panel. Esc leaves it.
- **What each run uses.** Under the code, a line shows how long the last run took, the RAM and CPU its programs used (now and at most) and how far GPU memory rose while it ran. A Python file counts as done when the file is, though its prompt stays open. Each file remembers its last run's line. Runs in a container show the GPU only.
- **Read code on a paired phone.** A phone can open projects', epics' and scratch folders on the Code page, read only: files, Ctrl+P, search and the git panel. Edits, runs, helpers and every other folder stay on the main PC.

## 0.77.0 (2026-12-16)

- **A debugger for Python.** Click the margin beside a line (or press **F9**) for a breakpoint; breakpoints stay with their lines as you edit and are kept for next time. **Debug** runs the file on this PC (Python, a .venv or a conda env) and stops there: the line is highlighted, with its local variables and the call stack above the editor. **F8** continues, **F10** steps over, **F11** steps into, **Shift+F11** steps out, **Stop** ends it. An error nothing catches stops it at the line that failed, so you can see the values that caused it. Afterwards the Python prompt stays open with the file's variables.
- **Run setups.** The **⚙** beside Run keeps arguments and environment variables for each file. Run (F5) and Debug use them; Rust arguments go after `cargo run --`.
- **Packages.** Deep view lists the Python packages installed where the file runs (this PC, the .venv or the conda env) with a filter, and **Add** or **✕** installs or removes one with pip (or uv) in the Terminal panel, so you see it happen.

## 0.76.0 (2026-12-16)

- **See a task's change to your open file.** While a task works in the folder you have open on the Code page, Forge looks at the file every few seconds. A change it makes shows in place, highlighted, with what was there struck through: **Accept**, or **Reject** to put yours back. If you have unsaved edits of your own, Forge asks which copy to keep, as before.
- **Complete as I type.** Pick a small, fast model in Deep view › Complete as I type (off by default). After a short pause at the end of a line, its suggestion shows in grey: **Tab** takes it, **Esc** drops it. It runs on this PC.
- **Charts in the side panel.** `plt.show()` in a Python prompt the Code page started saves the chart and shows it under Variables (the last four, click for a bigger view), instead of opening a window.
- **Outline.** Deep view lists the file's functions and classes (Python, Rust, JavaScript); click one to go there. **Alt+Left** goes back to where you were before a jump, a click in the outline, or going to another file.
- **Git panel.** Deep view shows the branch and what changed since the last commit. Click a file for its diff and history; tick files, write a message and **Commit** (with your own git name).

## 0.75.0 (2026-12-16)

- **Ask about this code (Ctrl+K).** Select some code on the Code page (or put the cursor on a line) and pick **Explain**, **Fix**, **Write tests** or **Tidy**, or type what to change and press Enter. A fix or change goes straight into the file, highlighted, with the old code struck through above it: **Keep** or **Undo**. **Try another model** asks again about the same code with a model you pick. Tests go into `tests/test_<name>.py` (Python) or the end of the file (Rust) when you say so.
- **Make a task from this.** In a project's folder, hand the selected code and your note to a normal project task. Its changes come back for you to review as usual.
- **Variables panel.** Deep view shows the names in your Python prompt: type, size (length or shape) and value. Data frames and other objects show their type and shape only, so looking never slows or changes your code.
- **Tidier cells.** A ▶ beside each `# %%` line runs that cell. A cell now goes to the prompt as a short `_cell(3)  # Daily highs` line, and its errors point at the file's own lines.
- **Ctrl+P** jumps to any file in the folder by a few letters of its name; **Ctrl+Shift+F** finds a word in all the folder's files.
- Python prompts on this PC (Python, a .venv or a conda env) start through a small helper in Forge's data folder; prompts in containers work as before.

## 0.74.0 (2026-12-16)

- **A Code page for your own coding.** A new **Code** link in the sidebar opens a calm editor: a file list, tabs and the code, nothing else in Simple view. Open a project's folder, an epic's folder, any folder on this PC, or Forge's scratch folder. Files save by themselves a moment after you stop typing; a file changed on disk meanwhile (by a task, say) is never written over, and you pick whose text to keep.
- **Earlier versions of every file.** Each save keeps the text it replaced for 30 days (up to 100 a file), in Forge's data folder. Deep view › Earlier versions › **Bring back**.
- **Run it where it belongs.** **Run F5** runs the file in the place picked under **Runs in**: Python on this PC, the folder's .venv, a conda environment, an epic's container or a fresh container. Rust files run with cargo (the right binary or example). JavaScript, shell, PowerShell and Go files run with their usual program. Runs show in the Terminal panel.
- **A Python prompt that keeps your variables.** After a Python file runs, its prompt stays open. **Run cell** (Ctrl+Enter) sends the `# %%` cell you're in, or what you selected, to that same prompt, so you can try things a piece at a time, like IDLE but with cells. Errors point at the cell's own lines.
- **Python and Rust help.** Python gets ty (errors as you type, types on hover, go to definition) and ruff (tidy on Ctrl+S, lint in Problems). Rust gets rust-analyzer. **Tests** runs pytest or cargo test, **Check** runs the project's own check command (or ruff / cargo clippy). If a helper isn't installed, the side panel offers **Install** (uv, pip or rustup). Other languages get colouring.
- **Open in Code** on each project and epic. Tasks in that project are told which file you have open and what you selected, so you can say "tidy the function I've selected". A banner shows when a task is working in the same folder.
- The Code page works on this PC only; a paired phone can't read or write files through it.
- Fixed: a command with quotes in it, opened in the Terminal panel on Windows (cmd.exe), could fail with a quoting error. It now runs from a small batch file.

## 0.73.2 (2026-12-11)

- **News schedules get the web.** A schedule made from a chat (like "every weekday at 7am, give me a Morning Brief") copied the chat's permissions, which have no web, so its runs said they had no way to search. Asks for the news ("headlines", "morning brief", "the news from the last 24 hours") now count as needing the web, the same as "look up" or a link. A schedule with no permissions of its own runs with the research ones when its words need the web, including schedules you already have. Your default profile, if you set one, still wins.
- **Allow web sticks for schedules.** "Allow web and run again" on a scheduled run also gives the schedule's later runs the web.
- **A Web switch on each schedule.** A schedule's page has **Can it use the web?** with **On** / **Off** and why it is set that way (your pick, or Forge's guess from what it asks). Schedules that can use the web show a 🌐 Web badge in the list.
- **Pick the search engine in the window.** Settings › Tools inside tasks › Web search has **Search with**: Brave (your key), Browser on this PC (DuckDuckGo, free) or DuckDuckGo (free). Your pick wins over `[search] provider` in forge.toml, and Noticed news stops using Brave when you pick a free one.

## 0.73.1 (2026-12-11)

- **Forge finds conda in more places.** Besides PATH, it now reads conda's own list of environments, the installer's registry entry, and looks for miniconda3, anaconda3 and miniforge3 under your user folder on every drive (so a Miniconda on D: is found). If it still can't, This PC › Environments lets you paste conda's folder, kept for next time; **Change** does the same when it found a different one.
- **Environments made outside conda's folder show by their path** (one made with `conda create -p`), instead of a bare `env`.

## 0.73.0 (2026-12-11)

- **Tools and runbooks on a timetable.** Give one of My tools, a project's saved command or a runbook a **Runs by itself** time in plain words ("every Sunday at 9am"). It runs in the Terminal panel (or starts a runbook run) and lands in the history; a notification says when one fails. Schedules lists them with their next and last run.
- **Tools kept as files.** A tool can be a `.toml` file in Forge's `tools` folder, or in a project's `.forge/tools` folder so it travels with the project's git repository. **Keep as a file** moves one of My tools there. Files that can't be read are listed in Library › Tools.
- **Your tools in `forge mcp`.** Claude Code and other MCP clients get `forge_tools` (find a tool in plain words) and `forge_tool_run` (run it by name; it shows in the Terminal panel and history). A tool that changes things answers with its exact command first and runs only when asked again with `sure`.
- **Room on the GPU before a container starts.** Containers that use the GPU show a GPU chip with the memory they need, measured two minutes after Forge starts one, or typed by you. Starting one that won't fit says so, with what Ollama holds, and offers **Unload the models and start** or **Start anyway**, instead of an out-of-memory crash.

## 0.72.0 (2026-12-10)

- **Every container on this PC, not only Forge's.** This PC › Containers now lists all your Docker containers (Open WebUI, InvokeAI, compose services and the rest) with their state, ports, CPU and memory, and how much of the PC Docker may use. Each has **Logs** (followed live in the Terminal panel), **Shell**, **Start**, **Stop** and **Restart**.
- **Why did it stop?** Reads a stopped container's exit code, whether it ran out of memory, its restart policy, health and last lines, and says in plain words what happened and what to try.
- **Update image.** Pulls the newest image after you say yes; a compose service starts again on it (volumes stay), and a `docker run` container is told it keeps the old image until made again. A notification says when it's done.
- **Watch for me.** Tick Watch on a container and Forge tells you when it stops without you, restarts or comes back.
- **Free up space.** What images, containers, volumes and the build cache take and how much could go, with buttons to clear the build cache, dangling images and stopped containers. Running containers, tagged images and volumes are never touched.
- **Runbooks.** Library › Runbooks keeps jobs done in steps: commands Forge runs in the Terminal panel (in a folder or a conda environment), steps only you can do (the run waits, for days if need be), and asks for a model (a task the run waits for). Pause and resume a run; a failed step waits for you to retry, skip or stop. Notifications when a run needs you, fails or finishes.

## 0.71.0 (2026-12-10)

- **A tools library, so you don't have to remember commands.** Library › Tools has 50 ready-made commands for the programs on this PC: Docker (a container's last lines, why did it stop, restart, update an image, free up space), Git, Ollama, uv, WSL, the GPU and conda. Type what you want to do in your own words ("why did my container stop"). Each tool says what it does and how careful to be: **Safe** only looks, **Asks first** starts or opens something, and **Changes things** shows the exact command and waits for your yes. Values come from lists Forge fills from this PC (your containers, images, conda environments, Ollama models, WSL distributions) or a box with a default. A tool runs in the Terminal panel in a shell that stays open, so you can answer it or type more. Tools whose program isn't on this PC say so.
- **My tools.** Your own commands for anywhere on this PC, beside each project's saved commands, with the same `{ask:Name}` boxes plus `{pick:Name=list}` lists and `{ask:Lines|200}` defaults. Add them on the Tools page, from a built-in tool (**Save to My tools**), or from the history.
- **Command history.** This PC › History keeps every command a task ran, every tool and saved command you ran, and what your shells ran first, for 90 days (the Terminal panel keeps an hour). Search it, see what each printed, **Rerun** it where it ran (its folder, or its container), or **Save as tool** to My tools or a project. An ended command in the Terminal panel has **Run again** too.
- **Your conda environments.** This PC › Environments lists them like containers: Python version, packages, size and what of yours runs in each. **Terminal** opens a shell inside one, **Packages** lists what's installed, **Export** keeps its `.yml` in Forge's data folder, and **Remove** keeps that `.yml` first and never touches base. **Clean conda's cache** frees disk space. New shell in the Terminal panel lists your environments too.
- **Saved commands can run in a conda environment.** Pick one when you save a project command or one of My tools; Forge switches into it before running.
- **Tasks run your saved commands by name.** A new `run_saved` tool runs a project's saved command or one of My tools by name, with its values, through your usual rules and approvals, so a model uses your way of building and testing instead of guessing.
- **`forge tool`.** Find a tool or saved command from a terminal by plain words (`forge tool container logs`), fill in its values, and run it there; anything that isn't Safe asks first.
- Saved project commands now show their output live in the Terminal panel while they run.

## 0.70.0 (2026-12-10)

- **Reports: scheduled news you can read like news.** A schedule set to **Report** shows each run as a dated issue on the new **Reports** page: a one-line **In short**, what's new with its links as buttons, a small **No change** row, and what the model assumed. Flip through older issues down the side (**Hide "Nothing new"** skips the quiet days). Score, steps, checklist and tokens are folded under **How this issue was made**, and **Ask about this issue** opens the task. The **Reports** link appears in the sidebar once a schedule is set to Report, with a count of new issues.
- **What sends a schedule to Reports is one switch.** Each schedule's page has **Show results as: Report or Task**, with why it is set that way, and your pick always wins. The starter news schedules (Local AI news, NZ tech news, Forge repo check, Power vs cloud, What I asked this week, Week wrap-up) start as Report; every other schedule stays a Task until you switch it. Forge marks a repeating schedule whose ask reads like news with **Task · report?** on the Schedules list and suggests it on Reports, with its reason, but never switches one by itself. One-off tasks, epics, a watch schedule's cheap checks and rounds schedules never go to Reports.
- **Reports are written to be read.** A schedule set to Report is asked to write each answer as an issue: an In short line, then items marked NEW or NO CHANGE with their links. An answer in another shape still reads cleanly.
- **Home and the task page point the way.** Home gets a **Today's reports** box with each report's newest headline (a dot means unread), and issues no longer fill **Results to read** unless you marked them important; a run that fails still shows there. A task that is an issue of a report says so at the top, with **Open in Reports** and **Show as task instead**.
- **Links in answers work.** Every answer now shows `[name](address)` links and bare web addresses as links that open in your browser, instead of raw text, and numbered lists show as lists.

## 0.67.0 (2026-12-10)

- **A Terminal panel on every page.** Every command a task runs now shows as it prints, on this PC or in a container, waited for or in the background: no more waiting for a command to end to see what it did. The panel sits at the bottom of every page with a tab per command, and hides to a thin bar that still says what's running and whether anything waits for you. Simple pages start with it hidden, Deep pages with it open; each page remembers what you pick, and Ctrl+` shows or hides it. **Pop out** opens it in a window of its own, and **This PC › Terminal** lists every command of the last hour.
- **Answer a command that asks.** Until now a command never got any input: a "Continue? [y/N]" took its default straight away. Now, when a command on this PC stops on a question, the panel opens by itself (or only lights up the bar, or never: your pick in its header) with **Answer y**, **Answer n**, **Use its default** and a box to type into. If nobody answers, after about 20 quiet seconds it gets its default answer, as before.
- **Your own shells.** **New shell** opens PowerShell, Command Prompt or WSL in the task's or project's folder, and on an epic's page a shell inside the epic's container. They run in a real terminal (ConPTY), so programs that need one work. Typing and shells work only on this PC, never from a paired phone, and Forge doesn't keep what you type. Update when quiet waits while a shell is open.
- **Tasks hand you the steps only you can do.** A new `hand_to_you` tool: when a command needs a password, a sign-in or a phone code (`docker login`, `gh auth login`), admin rights, or your hands, the task asks you to run it and waits, so its run slot is free. Its card shows the command with **Copy**, **Open a terminal here** (Windows Terminal in the task's folder, with the command run), **Run it in the Terminal panel**, a box for what it printed, and **I've done it, carry on** or **Skip this step**. The model then checks it worked. A command that asks for a password, or prints that it needs a terminal or admin rights, comes back to the model with a note to hand it to you instead of trying other ways around it.
- **The last line on the card.** Home's Working now, a task's "Writing now" and an epic's new **Working now** box show each running command's last line; press it to see the command in the panel.

## 0.66.3 (2026-12-10)

- **No stray "New output" button on Home.** A task's page shows a "New output ↓" button when more output arrives below where you are. Its style overrode the setting that hides it, so once it appeared it stayed on screen, even after you left the task, floating at the bottom of Home with nothing to scroll to. It now hides when you reach the end or leave the task, and only a task's page can show it.
- **"Your day" doesn't repeat itself.** The day summary added the last four half-hour notes, and a long stretch in one program gives notes that say the same thing ("a solid half hour focused in Claude" three times). It now keeps up to three notes that say something different.

## 0.66.2 (2026-12-09)

- **Release builds stop failing on two test hiccups.** The v0.66.1 Windows build failed on a test that waited for a Noticed look: every Forge service in the test run shared one "a look is running" flag, so one service's slow look held up another's. Each service now has its own flag (on your PC there is only one service, so nothing changes there). A second test's fake model server could hand a scripted reply to a request that reached it late on a busy runner; it now waits for the request before answering.

## 0.66.1 (2026-12-09)

- **Turns no longer stop empty because the model ran out of room.** A trial of qwen4:35b-a3b on a research pair turn (task #302) ended three times with "the model stopped without an answer, even after being asked 2 times to carry on", and waited for you. Its window was only 16k: the model (35 GB) is bigger than the 32 GB GPU, so Forge gave it the smallest window. The pair turn's ask, the draft and a few search results took about 14k of it, and the model then thought until the window was full, so no answer came out. Asking it to carry on sent the same full conversation back, with folded steps brought back on top, and it filled up again.
- **Mixture-of-experts models bigger than the GPU get a real window.** A model like `35b-a3b` runs partly from RAM at little cost, so Forge now counts the PC's RAM for it: it gets the biggest window (up to `max_context`, 64k by default) whose cache takes at most a quarter of the GPU, keeping 8 GB of RAM for Windows. qwen4:35b-a3b goes from 16k to 64k on your PC. The Models page shows the same window.
- **A turn that fills the window gets room, not a "carry on".** Forge now sees a turn that used the whole window without answering. It folds older steps at once, keeps the conversation to half the window for the rest of the run, tells the model it ran out of room and to answer from what it has, and the second time turns the model's thinking off. Folded steps are only brought back when they fit. If it still can't answer, the reason says it ran out of room in its window.
- **Trial runs don't wait for you.** When a model hands back a trial, bake-off or replay task, that is how it did on the test: the task now fails with the reason instead of landing on you as "waiting for you".
- **Resuming starts clean.** A resumed or carried-on run drops the earlier run's empty turns and the "carry on" asks after them, so it doesn't start with the window full of dead ends.

## 0.66.0 (2026-12-09)

- **Forge starts even when its service got stuck.** A background service that was still running but had stopped answering (as 0.64.0 could, after it locked itself up while stepping aside) kept hold of its port, so opening Forge started a second one that could not listen, and all you saw was "the background service did not start". Opening Forge now waits up to 20 seconds for a running service to answer; if it still doesn't, Forge ends it, notes that in forged.log, and starts a fresh one. If it can't end it, the message says to end forged.exe in Task Manager.
- **Web searches on This PC's charts.** Live use's **Recent use** and **Over time** each have a **Web searches** chart: paid (Brave), free, answered from the cache and stopped by a limit, a minute at a time (or in Over time's steps), with the totals for the range under it.
- **Tasks running in Recent use, GPU power in Over time.** Recent use has a **Tasks running** chart (how many Forge tasks ran, a minute at a time), as Over time already had. Over time has a **GPU power** chart (average watts in each step) next to its highest-power tile.

## 0.65.0 (2026-12-09)

- **Web searches can't run away any more.** On 8 Dec Forge sent about 465 searches to Brave in one day, where 0 to 50 is usual. Nearly all came from research pairs: about a dozen pair questions ran that day, each turn of a pair searched again (6 searches a turn on average, 46 in one turn that never finished), and the other model's turns searched the same ground in other words. Only 2 were word-for-word repeats.
- **A search cache.** The same words (in any order, small words left out) within 24 hours get the stored results from any task, and nothing is sent. Inside one question (a task with its steps, or a pair with its turns), a search that shares most of its words with an earlier one gets that one's results back, with a note to the model to use different words for something new.
- **Search budgets.** At most 10 searches in one task (one pair turn is a task) and 30 in one question with all its steps and turns; past them the model is told to work with what it found. At most 100 paid Brave searches in any 24 hours, Noticed's news searches included; past that, task searches use the free search and Noticed skips its news searches.
- **See and change them.** **This PC › Health › Web searches** shows every search by day (paid, free, from the cache, stopped by a budget), the questions that searched most in the last 24 hours, and the four limits to change (0 for no limit). Live use has a **Web searches, last 24 h** tile, and each task's page shows its searches (and its whole question's) against the limit.

## 0.64.1 (2026-12-09)

- **This PC no longer freezes, and stepping aside works again.** In 0.64.0, the first time Forge stepped aside with nothing to wait for, it locked its own list of other apps' AI use twice and never got it back. Stepping aside then stalled: nothing was unloaded, and This PC, which reads that list, never opened. Restarting Forge cleared it until the next time.
- **Forge steps aside while InvokeAI makes an image, even mid-task.** While a Forge task was generating, Forge took a busy GPU to be its own work, so it never noticed InvokeAI starting an image next to it. Both then fought over the GPU: Windows spilled the overflow into system memory, the GPU showed 99% busy at a fraction of its power, and an image that takes seconds took ten minutes. Forge now watches InvokeAI's queue every 8 seconds and steps aside at once while an item is in progress. An app asking Ollama for a model of its own steps Forge aside too, once it keeps at it for about 20 seconds. Apps on the never-step-aside list are left out.
- **VRAM that Windows can't name still counts.** Windows often doesn't say which program holds VRAM, and never for one in Docker or WSL such as InvokeAI. Forge now works it out: the VRAM in use, less what Ollama's models hold. When other programs hold more than `max_other_vram_mb` and the GPU is nearly full, Forge steps aside ("other programs hold about 9.6 GB of VRAM and the GPU is nearly full").
- **No reloading into a full GPU.** After Forge unloads its model to step aside, its paused task no longer loads it straight back the moment the other app goes quiet. An app such as InvokeAI keeps its model in VRAM after it finishes. Forge waits until what it freed fits again, and says so: "waiting for room on the GPU: other programs hold about 10.7 GB, and Forge's paused work needs 20.9 GB back".
- **No starting before Forge has looked at the PC.** Right after Forge started (after an update, say), a task could start before the first reading of the PC, which skipped the check that its model fits next to what else is on the GPU. A task resumed after the update to 0.64.0 loaded a 22 GB model next to 10 GB that way. Forge now waits for that first reading, which takes a moment.
- **Cancelling a task stops its child steps too.** Cancelling a research pair left its running turn going, with nothing on the list to stop it and the GPU still busy. Stopping or cancelling a task now ends its unfinished child steps (a pair's turns, the parts a task was split into). Cancelling a pair again ends a turn left running before this fix.
- **Stopping a task frees its model at once.** When you stop or cancel a running task, Forge drops its request and unloads its model when nothing else uses it, instead of leaving it loaded until Ollama's keep-alive runs out. Ollama can't unload a model while a request is open, which is why `ollama stop` showed "Stopping..." and nothing more.

## 0.64.0 (2026-12-09)

- **Apps that log their own AI calls show call by call.** An app that writes one JSON line for each model call it makes (when it finished, the model, seconds, whether it worked; the job, tokens and GPU watts if it has them) in `.jsonl` files can now be added under **This PC › AI use › Apps' own AI logs**: give it a name and the folder (`%LOCALAPPDATA%` and other variables are filled in), or put it in forge.toml as `[[ai_use.app_logs]]` with `name`, `folder` and `step_aside`. Forge reads new lines every 10 seconds, and the first time takes the last 90 days. Each app gets a card with its calls, model time, GPU power and cost, **By job**, **By model** with its speed in tokens a second, **Why calls failed** and what took the most model time. Its calls are runs like any other app's, in the lanes, the by app and by model tables, Every run and the CSV.
- **The same app is counted once.** When the log's calls line up with a program Forge saw connected to Ollama (same model, same time, three times or more), Forge knows they are one app: that program takes the app's name and its guessed runs give way to the log's exact calls.
- **Forge steps aside while such an app works.** While its log shows a call in the last two minutes, Forge pauses its tasks and frees the VRAM its models hold, even when Forge itself is busy on the GPU, where a busy GPU alone couldn't tell who was at work. The step-aside reason names the app and its model. Untick **Step aside while it works** (or `step_aside = false`) to leave it out; calls to cloud models never count. Live use's **Using the GPU right now** shows the app at work, and a model it uses stays loaded when Forge unloads its own.
- A call that failed because the GPU ran out of memory goes under **Problems with model runs** (and the Problems page), with what was running at the time.

## 0.63.0 (2026-12-09)

- **Research pairs settle sub-questions first.** When an answer hinges on something the two must agree on before it can be judged (asked for the best country, *how do we judge "best"?*), the drafter or reviewer can raise it with a "Sub-question:" line and a "Why first:" line. The two settle it in a short side debate (at most 2 reviews by default, same Agree at), and the main debate goes on with their agreed answer; the final answer says how it was settled. It does not count toward Most rounds.
- **Clear rules for what counts.** The models are told: how to measure or rank, what a key term means, or the scope. Forge turns down one raised after round 2, a third one, one with no reason, a fact to look up ("how many…"), the main question reworded, or a repeat, and the debate shows the reason.
- **A tick box for it.** Settings › Research pair has **Sub-questions settled first** (on by default, with the side debate's most reviews), each pair's page has **Sub-questions first**, and the ask box offers it under Research pair.
- **Seen in the debate and on the chart.** Each side debate is folded inside **See the debate** where it happened, and shows as an **S1** marker on the agreement chart and in its table.

## 0.62.1 (2026-12-09)

- **A research pair turn that comes to nothing is tried again.** A revision that sent only its list of changes ("all five points addressed") left the reviewer nothing to review, so it scored 0% and the round counted toward the cap. Forge now spots a revision much shorter than the last whole draft once its answers to the points are taken out, and a review that says there is no draft, comes back empty or gives no "Complete: NN%" line. Each is asked once more, told why, and the failed try does not count as a round. The debate marks such a turn "Not counted as a round".
- **The reviewer always gets the whole draft.** Reviews and revisions are handed the latest whole draft; if a revision still sends only its changes, they come after that draft, marked as changes to it. The drafter's ask now says the reviewer sees only what it writes in that turn.
- **A research pair turn never stops to ask you.** A revision once asked "save it to a file, or is this message enough?" and sat waiting. A pair's turns are no longer offered `ask_human`, `ask_for_space`, splitting or follow-up tasks, and are told their reply goes to the other model; one that asks anyway is told to go with its own recommended answer and write the whole reply. A turn already waiting on such a question can be moved on with **Use the recommended answer**.
- **Pairs that drift apart are steered, and say so.** When the drafter's and reviewer's % move apart (say 20, then 45 points), the drafter is told to change the draft or disagree rather than mark the same point fixed again, and the reviewer to check off its earlier points and name what would reach the bar. Every review after the first now sees its own last review. A pair that stops apart says it drifted apart, with the gaps, and its note offers Go more rounds or another drafter or reviewer.
- **Home's research pair options name the defaults.** "Agree at: as Settings" and the like now say what Settings has, such as "Agree at 85% (default)", "At most 4 rounds (default)", "Drafter: Balanced (default)", and the model pickers say how Forge picks ("the best for the task", "a different one").

## 0.62.0 (2026-12-09)

- **Push a model up or down.** Each model under Models › Installed models now has **How often to use it**: **Use less**, **Normal**, **Use more** or **Use a lot**. Use more gives it about 1 in 7 of your everyday tasks that it is reasonably good at, even when another model ranks first; Use a lot about 1 in 3; Use less hands about half of its picks to the next best model. This replaces the **Give it a turn** box, which did nothing unless you had also set a share per kind of work; ticked boxes become Use more. The per-kind share is now **Extra for Use more**, on top. Epic steps, split parts, bench and builder tasks still always get the best pick.
- **Installed models' columns say what they are.** Each number now carries its unit ("4 runs, last 6 d ago", "64.3 tokens/s"), the GPU column is **Fits the GPU?**, an empty Best at reads "not first pick yet", and the ⓘ explains every column.

## 0.61.2 (2026-12-09)

- **PC readings are kept for 180 days.** The power, VRAM and heat readings taken during runs (about 30 MB a week) were never cleared. Once a day, readings older than 180 days are now removed; each run keeps its average power, so costs don't change. Set `keep_samples_days` under `[limits]` in forge.toml (0 keeps them for good); This PC › Limits shows it.

## 0.61.1 (2026-12-09)

- **Times in the service log.** Every line of `forged.log` now starts with the date and time on this PC, with its offset from UTC (`2026-12-08 22:07:31 +13:00 ...`), so a problem in the log can be matched to what you were doing. A crash also leaves a line there naming its crash file.
- **The Bench page opens at once.** Looking up one task's runs read every run Forge ever kept; the Bench page did that for each recent task while it looked for ones worth adding, which took seconds on a busy PC. It now reads only that task's runs, which also speeds up every other page that shows a task's runs.
- **AI use looks with less work.** Finding who is connected to Ollama ran `netstat` twice every 2 seconds. It now runs it once, and only when a model other than Forge's is loaded or the GPU is busy without Forge (otherwise every 30 s). Its runs and problems past 90 days are cleared daily, not only at start-up.
- **Old Ollama crashes no longer come back as new.** Lines in Ollama's log without a time of their own (a CUDA out-of-memory line from the model runner, say) were given the time Forge read them, so every restart listed the same old crash again and sent it to Problems. They now take the time of the log line before them.
- **Stopping a command ends what it started, on Windows too.** A command that ran out of time, or a background command you stopped, had its `cmd.exe` ended before Forge asked Windows to end its whole tree, so a server or build it started kept running. The tree is now ended first.
- **A schedule's check that keeps failing stops waking the model.** When Forge's own check (a page, a command or a file) fails, the model runs once to say what's wrong; while it keeps failing it no longer runs on every look. The schedule shows the error, and the model runs again as soon as the check works and sees a change.
- **Docs vectors wait while a task needs the GPU.** Filling in the docs library's search by meaning now waits while a task runs and the GPU has less than 3 GB free, so the embedding model never pushes the task's model out of VRAM. Searching by meaning reads stored vectors off the service's main threads.
- **Important results behave.** A starred result you had read came back as unread after four days; read marks are now kept as long as a result can show. Making a schedule or project important no longer brings back every old unread result in it: its results from then on are kept, for up to 30 days.
- Home asks for the Try Forge examples once a minute instead of every two seconds.

## 0.61.0 (2026-12-08)

- **Commands that run in the background.** A task can start a build, a test run or a server with `run_command` and `background: true`, keep working, then look in with `check_command` or end it with `stop_command`. When a command ends, its output goes back to the task at its next step, so the model never sits waiting. Up to 4 per task; each stops after an hour, and all of a task's commands stop when its run ends. **This PC › Live use › Running commands** lists them with a **Stop** button. Stopping, or any time-out, now ends the whole tree of programs a command started, not just cmd.exe.
- **Schedules look first and only wake a model when something changed.** A timetable or watch schedule can have a **Look first** check: a web page, a command you type, or a file, optionally narrowed to the lines that match a word. Forge checks it (with no model), and when nothing changed since last time it notes "No change, so no model run" and waits for the next time. When it did change, the task is told what changed. Each schedule shows when it last looked and how many runs it skipped.
- **Docs search by meaning, then re-ranked.** Besides matching words, the Docs library now finds sections by meaning using a small local embedding model, filled in the background when the PC is free (it waits while Forge steps aside). The two lists are merged and a chat model reads the best few and drops the ones that don't answer the question. Library › Docs › **How searching works** picks the models or turns it off, and shows which packs are ready. PDFs are now indexed page by page.
- **Citations go to the exact passage.** Answers that used the docs library mark claims with [1], [2] and so on. Click a number, or a source chip under the answer, to read that section, with **Open** to show the file itself (a PDF opens at its page).
- **Memory facts for one project.** A fact can be kept to one project: the model can choose "this project" when it remembers something, and the Memory page has a picker on each fact. Other projects' tasks don't see it. A project's settings can also say its tasks get only its own facts, not the ones for every task.

## 0.60.3 (2026-12-08)

- **Pick the research pair's models.** With Research pair picked, Options on the Home ask box has **Drafter model** and **Reviewer model** (Forge picks, as before, unless you choose). On a pair task's page, the Research pair card can swap either model: before it starts, it starts with them; once going, its next turns use them, and Go more rounds carries on with the models shown.

## 0.60.2 (2026-12-08)

- **Using the GPU right now tells work from waiting.** An app that stays connected to Ollama without asking for anything (one that checks in every few minutes, say) no longer shows as using the GPU because something else keeps the GPU busy: a busy GPU only counts as an app's work while one of its models is loaded. An app that went quiet shows as **Connected, idle** with when it last worked, and one that never asked for a model isn't listed at all.
- **Loaded models say when they free up, and Free memory lets them go now.** A model that only sits loaded reads **Loaded, idle — frees in 4 min** (from Ollama's keep-alive), under the app that last used it. **Free memory** unloads it at once; it is not offered while a running Forge task uses that model.
- **Who else holds VRAM.** Programs other than Ollama that hold VRAM are listed where Windows names them, and VRAM nobody can be named for shows as **Other programs**, so a full GPU with no model loaded isn't a mystery.
- **Stepping aside leaves your other apps' models alone.** When Forge gives way to something else on the GPU it now unloads only the models Forge itself used, and keeps any model another app is using right now. Before, it unloaded every model Ollama had loaded, including the one you had open in Open WebUI or another app. Pictures made in a task free only Forge's models too.
- **Forge gives way to programs that are actually in use, and doesn't get stuck on ones that are only open.** A full-screen app or a program on your step-aside list counts while you are at the PC (keyboard or mouse used within your away time) or while it keeps the GPU or CPU busy. Left open while you are away, with the PC quiet, it no longer holds Forge up. Presentations and running on battery still count at once.
- **A moment's spike is not a reason.** A busy GPU or CPU must keep up for about 20 seconds before Forge steps aside, so a page loading, a model warming up or a quick question in another app doesn't pause Forge's work. VRAM another program holds counts only while the GPU is busy with it or nearly full; idle VRAM is left to the check that a model fits.
- **Says who is using the GPU.** When the GPU is busy with an app Forge can name, the step-aside notice says so (for example "Open WebUI (gemma3:27b) is keeping the GPU 80% busy") instead of "something else", and This PC › Step aside lists it under that app.
- Browser screenshots get 90 seconds instead of 45 before giving up, so a busy PC (or the CI runner) doesn't fail them.

## 0.60.1 (2026-12-08)

- **Set the research pair's style from Home.** With Research pair picked, Options on the ask box now has **Drafter** (Careful to Wild) and **Reviewer** (Gentle to Harsh) beside Agree at and Most rounds, for that pair only. Left as Settings, they follow Settings › Research pair as before.

## 0.60.0 (2026-12-08)

- **This PC › AI use: every AI model run on this PC, not only Forge's.** Forge looks every 2 seconds at which programs are connected to Ollama and which model each asked for, so Open WebUI, a script that runs every morning, or another PC calling in each get their own runs. It also reads InvokeAI's queue (each image, its model, and whether it failed), and notes GPU work no app owned up to (inside WSL or Docker, say). Each run has its time, model, GPU power and cost at your rate. Pick Today, 7 days or 30 days: share of AI time, a lane per app across the day, by app, by model, every run (Export CSV).
- **Problems with model runs.** Driver resets (TDRs, nvlddmkm), GPU and hardware errors, out of VRAM or memory, model crashes from Ollama's log, AI app crashes, containers killed or stopped, sudden restarts and blue screens, from the Windows event log (the last 30 days), Ollama's log, InvokeAI and Docker. Each says what was running then, how full the VRAM was, the GPU's heat and power, and **What to try**. When a kind happens twice or more, **What they had in common** names the app, model, full VRAM or high power they shared. New ones also go to the Problems page.
- **Found on this PC.** Apps seen using a model, their models and usual time ("on 5 days, mostly around 7 am"), containers that use the GPU or Ollama, and programs holding VRAM. Name one ("Newsletter" for python main.py) and it shows by that name everywhere. **Where Forge looks** says which sources were found; `[ai_use]` in forge.toml sets InvokeAI's address (port 9090 by default), Ollama's log, the event log and Docker, or `off = true`.
- **Live use: pick 10, 20 or 30 minutes, 1 hour or 2 hours** for the recent charts (Forge now keeps two hours of 2-second readings; longer spans show the highest reading in each step). The charts gain GPU power, coloured lanes for the apps using models, and a red line at each problem. **Using the GPU right now** lists Forge's tasks, other apps and models that only sit loaded, and an **AI use today** tile adds up every app.

## 0.59.3 (2026-12-08)

- **Running out of turns no longer means nothing to show.** Five turns before a run's limit (40), the model is told how many are left and to start writing up. At the limit it gets one last turn without tools to write its answer from what it found, and that answer is kept on the run, marked as not finished. Before, a model that kept looking things up stopped with nothing.
- **A research pair keeps going when a turn runs out.** A draft or review cut short still counts: the next turn works from what it wrote. A turn that wrote nothing at all gets one more try, told to keep it short (no more than six searches or page reads, then write); only then do the rounds stop.
- **The final answer is handed everything.** The finishing run now gets each turn by name and model (Draft, Review 1, Revision 1…), with cut-short ones marked, and is told it is all there, so it no longer goes looking in the task folder for the pair's notes. With no draft at all, it is told to answer the task itself. When the rounds stopped because a turn did not finish, the note under the debate points to **Go more rounds**, which tries the rounds again.
- "Stopped after 40 model turns" now says what to do next: try again, try another model, or ask for less at once.

## 0.59.2 (2026-12-08)

- **The notification history reads properly again.** The bell's Notifications panel showed "nullnull[object HTMLDivElement],…" instead of the list. Every page that redraws part of itself now goes through one helper that leaves out empty parts and lists rows as rows, so the same slip can't show up elsewhere (the schedule form's "In plain words" box could also show a stray "null").

## 0.59.1 (2026-12-08)

- **Research pair is one press on Home.** "Forge will" gains a **Research pair** chip beside Answer now, Do it as a task, Plan it as an epic and Repeat it. It starts the ask as a task with the drafter and reviewer going back and forth, and Agree at and Most rounds are under Options. Picking Research pair in Options lights the chip too. Forge never guesses it: you pick it.

## 0.59.0 (2026-12-08)

- **The bench says Yes or No.** Models › Bench gains **Should you use it?**: every model the bench ran on its own gets one answer against your usual line-up. **Yes** (ahead by a task or more in both of its last rounds, or by two or more in one round of 3 runs each) comes with the kind of work it did best at and a **Promote for …** button. **No** offers Move to Reserve, or Remove for a scout trial. **Not sure** says why (a close round, rounds that disagree, an older bench version). The newest round of each model in the rounds table shows its answer. The Inbox and the model scout now give the same answer, with the same rules, and only compare rounds on today's bench version.
- **One switch for the bench.** **On**, **Only when I press Run** or **Off** replaces "Run each night", and covers everything that runs the bench by itself: the nightly round, the scout's trials, tuning trials, and the new second looks and check-ups. Before, turning the nightly round off still left model and tuning trials running. A line under the switch says what runs next. The Inbox's Background line offers **Only when I press Run** in place of Nightly off.
- **Close calls settle themselves.** While the bench is On, a model with one close round gets a second round by itself after the nightly round, and then a Yes or No.
- **Promotions handled properly.** One model is promoted for each kind of work: promoting another replaces it, and the bench and the Inbox say which first (before, the newest silently won). Models gains **Picked first for each kind of work**, with each promoted model's last bench answer and **Undo**. Each promoted model gets a weekly check-up round while the bench is On; behind twice, it shows **Undo?** and an Inbox card asks whether to undo it. Promoting a scout model also keeps it, so you are no longer asked Keep or Remove afterwards. A tried model waiting for your Keep or Remove stays On trial instead of quietly being used for real work. A model removed from the PC loses its promotion. The line-up's promotions can be undone one kind of work at a time.

## 0.58.0 (2026-12-08)

- **Home, a simple first page.** The ask box is always at the top, even when something needs you (it used to hide behind "+ New" in the Inbox). The full Inbox, with its reading pane and keys, is the tab beside it.
- **One box, and Forge guesses the kind.** Type what you want and Forge says whether it will answer now, do it as a task, plan it as an epic or repeat it, and why. One press changes it. Quick answers carry on in the same box.
- **Your usual.** Save asks you run often and put one in the box with a press. Asks you typed more than once lately are offered with a +.
- **Boxes for the day.** Needs you (allow, refuse or answer the first two right there), Working now, Results to read, Coming up, Forge noticed, This PC and Projects. **Edit Home** moves or hides them.
- **+ New on every page.** It, N and Tasks › New task all bring you to the ask box with the cursor in it.
- **One status line** in place of stacked banners: green when all is well, amber when Forge holds back, red for problems. Open it for the detail and the New tasks switch.
- **Answers first.** A task's page in Simple folds where it runs, its project, Python and model under **Setup**; Deep opens it.
- **Settings has a list of its sections** down the side and a filter box. **Tasks has a search box.** The bell shows how many notifications you haven't seen.
- **★ Important results don't get lost.** To read has chips for All, ★ Important, Mine, Schedules and Forge's own (remembered). Star a result and it stays at the top until you read it, however old and however many (others show for three days, 15 at most), and your phone gets a ping when it finishes. Star an ask before it runs (☆ Important by Start), or make a schedule's results important (its ··· menu) or a project's (Project settings). Important results are their own kind in notification settings.
- **Mark unread** on a finished task puts it back in Results to read. Project cards say "1 run", and the built-in inbox project no longer shows as one.

## 0.57.0 (2026-12-08)

- **How fast the pair agreed.** A research pair's page shows, under its meters, how many turns it took for both to reach the bar, how far apart they were after the first review, how fast that gap closed each round, and the model time used, with a chart of the drafter's and the reviewer's % turn by turn against the bar. Click a dot to read that turn in the debate; the folded **See the debate** row gets a small line of the reviewer's % too.
- **Your bar, per task.** **Agree at** (the % both must reach) and **Most rounds** sit on the pair's page next to Drafter and Reviewer, for that task alone, and on the ask box when you pick Research pair. Settings › Research pair still sets the defaults.
- **Go more rounds.** A finished pair can carry on: pick how many more rounds (raise Agree at first for a stricter bar) and it goes on from where it stopped, then writes the final answer again.
- **Research pairs compared.** Models gains **Research pairs: how fast they agree**: each drafter → reviewer pair with how often it agreed, rounds to agree, how far apart it started, its answer score and how far apart the two are on the variety map; the gap round by round; a grid of rounds to agree for each Drafter × Reviewer setting; and how alike two models are against how fast they agree. Filter by kind of work, time, Agree at and setting.
- Each turn now keeps the settings it went by, so the comparison stays right after a task's settings change.

## 0.56.3 (2026-12-07)

- **Forge no longer steps aside from itself.** Its own background model work (scores, the variety map, quick chat) made the GPU look busy with something else, so Forge stepped aside, unloaded the model it had just loaded and kept queued work waiting, about every five minutes while the variety map learned. Calls Forge makes to this PC's models now count as Forge's own work.
- **Faster task, cost and project pages.** Costs averaged every power reading ever kept (one a second of every run) each time. Each run now keeps its own average, so a task's page with a year of history loads in about 20 ms instead of 450 ms, and Costs, Projects, Look back and the day view in a tenth of the time.
- **A garbled tool call no longer fails the run.** When the model server can't read the tool call a model wrote ("expected element type <function> but have <parameter>"), Forge asks again, then once more with a word on it.
- **Fixes on trial are fairer.** A held-back replay you cancel no longer counts as a score of 0 against the fix, and replays still waiting when the trial is judged are cancelled rather than run for nothing.
- **Event triggers hold their hourly cap** when calls arrive at the same moment, keep a tidier record, and one unreadable GitHub answer no longer stops the other triggers' look.

## 0.56.2 (2026-12-07)

- **A research pair is one conversation.** Its drafts and reviews no longer show as separate tasks ([pair A1], [pair B1]…) in the task list, and they no longer notify you one by one: you get one notification when the final answer is written, saying how many reviews it took and why the rounds stopped. While it works, its row in the list says which turn it is on.
- **The debate, folded.** On the task's page the final answer reads on its own; every draft and review, in full with the tools each used, sits folded under **See the debate** above it, with the % each gave. The page follows the turns as they are written.
- **How creative, how tough.** Settings › Research pair gains **Drafter** (Careful, Steady, Balanced, Bold, Wild) and **Reviewer** (Gentle, Fair, Expert, Demanding, Harsh). Creativity changes what the drafter is told and its temperature; toughness changes how hard the reviewer pushes and how strictly it rates. A task's page can change both for that task.

## 0.56.1 (2026-12-07)

- **Deep now shows something.** Deep only revealed parts that a few pages marked, so on most pages (and on any task that had not run yet) it changed nothing. A task's page now has **Task details** in Deep: its full ask, model, freedom, Python, folder, branch, what it waits for and how often it was handed back, even before it runs. The Simple / Deep switch now shows only on pages where Deep changes something.

## 0.56.0 (2026-12-07)

- **Research pair.** A third choice on the ask box's Options, next to Two minds. One model drafts; a second reviews it with concrete suggestions, criticism and a **% complete**; the first revises and answers each point (fixed, or disagree and why). They go back and forth until both rate it at the threshold (85% by default), after four reviews, at the time budget, or when two rounds bring no gain. Then a finishing model writes the tidy final answer, with sources and a **What changed through review** list. Every round stays on the task page with both models' % meters. Settings › Research pair sets the threshold, rounds, minutes and finishing model.
- **Look-back fixes on trial.** A fix that adds a rule, sends a kind of work to the cloud or avoids a model is now tried on a held-back half of your past good tasks (none of them the ones that suggested it). Once those are scored, or after three days, it is kept if they score about the same or better and taken back if they get worse. Look back › **Fixes on trial** shows each one and how it went.
- **Playbooks from good runs.** A task that went well after being split into steps with roles comes back from the look back as a playbook draft, its steps shown with their roles. **Keep it as a playbook** adds it to Playbooks, ready to start on a new goal.
- **Freehand for strong models.** Cloud models and local ones of 24B or more can run freehand: a prompt of about 200 words, the shell as the only tool, and a meter of tokens, cost, turns and time after each step. Local models keep the full guidance by default. **Try on the bench** now tries freehand as one way of asking for a strong model, and it is kept only if it passes more tasks. Tick it yourself on Models › How each model is asked, and let cloud models run freehand with one switch there.
- **Models that manage their own context.** A new tool, my_context, lets a strong model list its conversation with each message's size, fold a stretch into its own summary, drop what it no longer needs, and read its meter and the epic's budget. Folded steps stay findable with recall_steps. Freehand runs have it; for other strong models the bench tries it.
- ⓘ help for the new cards, and **Why?** entries for the research pair, held-back trials, freehand and models managing their own context.

## 0.55.0 (2026-12-07)

- **Saved commands for each project.** Project settings has **Saved commands**: tests, a build or a deploy check saved once and run with one press in the project's folder on this PC, in the background, stopped after their minutes. Write `{ask:Name}` where a value goes and Forge asks for it each time (values can't hold shell characters). The last ten runs and their output stay on the card, which also shows on the project's Inbox. Tasks in the project are told these commands, so they test and build the way you do.
- **Tasks started by events.** Schedules › **Started by events**: a **webhook** trigger gets its own address and key, so a script, a build server or a home automation can start a task in a project. **Email** works through an email forwarding service that calls the same address with from, subject and text (Forge doesn't read a mailbox itself). A **GitHub label** trigger looks every five minutes for open issues and pull requests with the label and starts a task for each new one. Your standing ask comes first and the event's text after it, marked as outside text, so the task asks before anything that reaches outside. Each trigger has a cap per hour, a switch, a new-key button and an example `curl` to copy.
- **Speak an ask.** **🎤 Speak** beside the ask box, quick chat and a task's reply box records what you say, and Whisper on this PC writes it into the box for you to check (it needs speech to text set up once in Settings › Reading files). Nothing you say leaves the PC.
- **Read answers aloud.** Answers have **Read aloud**, with code and maths left out. Settings › Voice picks the voice.
- **Context fit.** In Deep, a task's page charts how full the model's context window got at each step of its latest run, with the line where Forge folds older steps and when it did, and a plain line on what to change.
- **Your year.** Activity ends with a square for each day of the last year, darker for more runs, with each day's runs, outcomes and minutes on hover, and the year's totals and busiest streak.
- ⓘ help for each new card, and **Why?** links from events and context fit to the research behind them.

## 0.54.0 (2026-12-07)

- **Step conversations that tell the story.** A long ask, like an epic step's requirements, shows as one line with the rest a click away. As the work goes, Forge adds short notes from the model's checklist: **Progress** (a line done, with what shows it), **Found**, **Decided** (with **Correct me**) and **Stuck**, from a one-line note models can now add to `update_checklist`. The tool calls behind each note, and behind the answer, are folded under it. When a step has notes, its answer shows as the **Result**, with a link to its changes in the code view.
- **Try again, another model, edit and branch.** A finished task's answer has **Try again** (the same model, asked afresh) and **Try another model…**. **Edit and branch** on your ask runs the edited ask as a new task set up the same way, so both answers stay to compare.
- **Maths in answers.** `$…$`, `\(…\)`, `$$…$$`, `\[…\]` and ```` ```math ```` blocks are drawn as maths (KaTeX, served by Forge itself, loaded only when an answer has some). Money like "$5 and $10" stays as text.
- **Quick chat.** **Quick** on the ask box answers a question straight away, with no tools, no queue and no task, using a model that is already loaded when there is one. The conversation stays in the window; **Make it a task** carries it over when work is needed.
- **Simple / Deep.** Every page has a Simple / Deep switch at the top right, remembered per page. Deep opens tool calls, run details, the Health tables and model evidence. Settings › How much detail sets what pages start as.
- **Why Forge does this.** A new Library tab explains the research behind how Forge uses models (judges, repeated bench runs, Two minds, sampling, tool design, long context, outside text, long runs, and the Freehand paper for later): what each found, what Forge does because of it, and where it shows. The ⓘ on those cards has a **Why?** link to it.
- ⓘ help for the conversation and the detail switch.

## 0.53.0 (2026-12-07)

- **Carries on after a crash or an update.** When Forge stops while a run is going (an update, a restart, a crash), the task now carries on from where it stopped instead of starting over. Calls that only read are run again. Anything that may have changed something (a command, a file edit, a web action) is not repeated blindly: the model is told it may or may not have happened, and to look before doing it again.
- **Steadier folding of long runs.** When older steps are folded to make room, the summary now has fixed parts (done so far, found, changed, decided, still to do), lists the files changed and shows the start of the two newest as they are now, and keeps the checklist.
- **Long output kept whole.** Output too long to show in full is still cut in the middle, but the whole of it is now kept in the task's folder under `.forge/output` (left out of git and Forge's copies), and the model is told where. `read_file` can read part of a file with `from_line` and `lines`.
- **Fewer cuts, faster replies.** Older tool results are cut only when the conversation no longer fits, and then with room to spare, so the start of the conversation stays the same and the model server can reuse its work. Each run counts its cuts.
- **Small-window mode.** Models › How each model is asked has a **Window** column: hold a model to 8k, 16k, 24k or 32k tokens so it fits on the GPU with room to spare. The GPU fit check counts it.
- **Forgiving edits.** `replace_in_file` now finds text that differs only in trailing spaces, indentation or line endings, and keeps the file's own. When nothing matches, it shows the closest lines in the file, so the model can fix its next try.
- **Tool calls written as text are run.** Some models write a tool call in their answer (`<tool_call>` tags, a JSON block or bare JSON) instead of making it. When it names a tool the task was offered, Forge now runs it rather than taking it as the answer.
- **Outside text is labelled.** Text from web pages, searches, documents and connections is wrapped with where it came from and a note that it is information to use, not instructions to follow.
- **Container check.** Forge now proves each container is locked down as planned before your rules let commands there go ahead without asking. A full check reads Docker's real settings (no network, every capability dropped, read-only system, no new privileges, process and memory caps, only the task's folder mounted, other folders read-only, no Docker socket) and runs escape probes inside it. It runs the first time, after each update, weekly and from **Check now** on This PC › Containers, where each container has a badge. A quick check runs whenever a container is made. While a check is missing, old or failed, those commands ask with the reason, and a failed check shows on the Problems page.
- **GPU busy in the last ten minutes.** This PC's ten-minute charts now include how busy the GPU is, as the longer ranges already did.
- ⓘ help for the new column and the container check.

## 0.52.0 (2026-12-07)

- **A model line-up.** Models › Line-up puts every model in a group: In use, Specialists, On trial, Reserve or Retired. Move a model, promote it for a kind of work (it is picked first for that work), or write a note; nothing moves without you, and Forge only removes a model from the PC when you press Remove. The avoid list now shows as Reserve.
- **Promote and move-out cards.** The Inbox suggests promoting a model that beat the current pick in its last two bench rounds, and moving out one that fell behind, went unused for 30 days, or has a near twin that does better. Each has Not now. Bench rounds on one model and scout results have Promote buttons, and the scout's Keep card can put the model straight into Reserve.
- **Give other models a turn.** A share (up to half) of the low-risk work of each kind can go to the models you tick, so Forge keeps learning about them. Never epic steps, sub-steps, bench tasks or builder work.
- **Model cards.** Each model has a card: good for, not for, special skill, how to use it and its limits, filled from its details, scores, bench rounds and votes, with what each line rests on. Your own lines win.
- **Arena votes.** On a Two minds task, say which of the two answers was better. Votes show on the line-up and the model cards.
- **Specialists and use_specialist.** A model in Specialists does one job for other models: drive a web page by looking at it (browser), look at a picture (vision), or answer a question (general). Tasks get `use_specialist` when one is on hand, and the planner is told who is. MolmoWeb served by vLLM works as the browser specialist: Forge shows it screenshots and does the clicks and typing it asks for, on the site it was given.
- **SGLang and vLLM backends.** Forge reads each model's window from the server and folds older steps before it fills, counts thinking for timing without putting it in the answer, sends pictures, and can turn thinking off through the server's chat template. **Run bench now** can pick the backend a model runs on.
- ⓘ help for the new cards.

## 0.51.0 (2026-12-07)

- **Done means checked.** Every task with a folder now gets a check, not only git ones: Forge guesses the usual one (including `pytest`, or `unittest` when pytest is missing, for plain Python tests) and runs it in the task's container when its commands run there. A guessed check that passes now counts. When the check passes in a git task, Forge runs it again on a fresh copy of the branch (your saved changes and new files, nothing git ignores), so work that only passed thanks to leftovers is handed back with the reason. You can turn the fresh-copy run off in Settings, under the feedback loop. Planned epic steps can name the files they must leave behind; a missing or empty one hands the step back.
- **An honest judge.** Each review model is first tested on three plainly bad answers. One that scores them above 4 out of 10 is too kind and is passed over, and the test is repeated each month. Models on the avoid list never judge. A score is capped by the evidence: 4 when the check failed, 5 when the run handed the work back. The judge now gives its reason before its scores. Settings › Scoring answers shows each model's test, with **Test them now**.
- **A bench from your own work.** Models › Bench lists your recent tasks that passed their check or that you scored 8 or more, each with **Add to bench**. Every task runs 3 times in a round you start or a model trial (once a night by default; change both on the page). A task passes when most of its runs pass, and each round also shows how many passed every run.
- **A locked bench.** The bench is locked by default, so rounds stay comparable: new tasks wait to join its next version (**Start a new bench version**), and turning tasks off or removing them needs it unlocked. Each round shows the bench version it ran on, and marks rounds on an older one.
- **Each model asked its best way.** Models › How each model is asked lists every model's sampling (its own defaults, its family's published settings, or steady) and, for models that think, whether its thinking goes back with its earlier turns within a task. **Try on the bench** runs a tuning trial: one bench round per way of asking, at night or as soon as the PC is free. The way that passes the most tasks becomes the model's tuning; a tie keeps what it has, and a setting you choose by hand is never changed by a trial.
- **Steadier releases.** A slow-starting MCP test server no longer fails the Windows release build, and one platform's failure no longer cancels the other. An MCP server can be given more time to start with `start_seconds`.

## 0.50.0 (2026-12-07)

- **Health.** A new **Health** tab under This PC shows how Forge is doing in numbers only: checked pass rate, longest queue wait, the asks you said yes to and tool errors up front, then a table of this week, last week and the last three releases (runs, done, failed, handed back, grades, waits, approvals, nudges, questions, model hours, cloud spend, problems). Each run now records the Forge version it ran on. **Copy for Claude** copies it all as Markdown, and the `forge_health` tool gives the same to Claude Code and other MCP clients.
- **Tool and feature use.** Health also lists every tool with its calls, errors and how often it was offered over the last 30 days, and for each unused one a likely reason (not set up, never offered, offered but skipped, failing) with a suggestion and a link to set it up. Pages you open are counted too.
- **Notifications that help.** A notification now starts with what is being asked, in plain words, with the command last. Epic steps and scheduled tasks no longer pop up when they finish, and bench rounds, epic milestones and memory notices go only to the new **Notifications** history in the sidebar. That history is kept across restarts; mark a notice **Didn't need this** or **Unclear** (with a note), and after three "didn't need this" of one kind Forge offers to stop that kind popping up.
- **A budget for each epic.** Give an epic a limit on GPU hours, tokens or cost on its page. At 80% of any of them the Inbox asks you to raise it, pause the epic or carry on; at 100% the epic pauses. The epic page shows a ruler for each limit and, at the pace so far, when it runs out.
- **Cloud spend pace.** Cost and speed shows this month's cloud spend against its cap: a ruler, an even-pace line, a dashed line for where this pace ends the month, and the day the cap would be reached.
- **Project activity at a glance.** Each project card shows a 30-day sparkline of its runs.
- **The scout skips models you already have.** A model the scout is waiting to try that you have already pulled yourself shows **Already on your PC** and **Bench now**, and its trial skips the download.

## 0.49.1 (2026-12-07)

- **Your reply to a hand-back reaches the model.** When a task handed work back and you replied, the next run replayed the old hand-back first and stopped again within a second, so the model never saw your reply. Now your reply is what the model reads, and pressing Run without a reply tells it to look again and try another way. The same hand-back twice in a row shows as one card.
- **An epic's container starts even when a drive can't be shared.** A folder or drive in **Let it read other folders or drives** that Docker can't see (a drive Docker Desktop doesn't share, a cloud or network drive, a folder that is gone) is left out, and the container starts without it. The steps are told it is missing, and the epic's Setup says what was left out. If the container still won't start, the step stops at once with what to do (restart Docker Desktop, or change the Setup, then Run), instead of letting the model try again and again with an empty answer.
- **New models get tried, and the bench is easy to stop.** The nightly bench round used to fill every night, so a model the scout picked waited for ever. A model waiting for its trial now takes the night (it is scored against the last nightly round, and the nightly round runs the night after), and the Inbox asks you to Keep or Remove it when it is done. The Inbox has one **Background** line for the round or trial running, or what a waiting trial waits for, with **Stop**, **Skip tonight** and **Nightly off**. The tray menu has **Stop the bench round** and **Skip tonight's bench** too.
- **Question cards show what they are about.** When a model asks you something, its card now shows what it wrote with the question, and up to three files from the task's folder that it names (a report it wants you to judge, say) with their start and a link to the code view. Models can name them in a new `show` field of `ask_human`.
- **Details stays open.** **Details** under an answer or under **What went wrong** no longer closes when the page refreshes, and nor do **Show the JSON** and **+N more** sources.
- **Merge goes back where the task began.** Forge notes the branch a task started from. If your copy has since moved to another branch, **Merge** moves the task's branch on there without touching yours when it can, and otherwise asks you to switch first, rather than merging into whatever is checked out. With **Full** git freedom, Forge pushes the branch it merged into, by name, instead of a bare `git push`.
- **A loop guard.** A model that makes the same tool call and gets the same result a third time is told it is going round in circles; the fifth time, the run is handed back to you.

## 0.49.0 (2026-12-05)

- **A task waiting for you no longer holds up the queue.** A task that stops to ask a question or for an approval gives up its place, so the next one starts; when you answer, it carries on as soon as a place is free (it says so while it waits). Its model's VRAM counts as free meanwhile. Before, one waiting task could hold every other task back.
- **Background work goes last.** Bench rounds, model trials, replays, bake-offs and scout tests queue behind your own tasks (Do this next still puts one first).
- **Updates wait for a quiet moment.** **Update when tasks finish** in Settings › Updates (and on the update banner) installs the new version once nothing is working, starting nothing new meanwhile; **Update now anyway** and **Cancel** stay on the banner. **Stop them and update now** is still there.
- **See the time lost to stepping aside.** This PC shows how long Forge stood aside today and this week, why (full-screen programs, busy CPU or GPU, programs on your list), the programs behind it and how often work was waiting. **Never** next to a program tells Forge to stop giving way to it (`never_step_aside_for` under `[limits]`), and the Inbox says when Forge is stepping aside and since when.
- **A quieter Problems page.** The same problem from the same place is counted once, however far apart it happens, and existing repeats are merged when Forge starts. A restart of the PC no longer leaves a "did not shut down cleanly" warning.
- **Sharper diffs.** Inside a changed line, the words that changed are tinted, in the task's Changes and in the code view (inline and side by side).
- **Review since last time.** The code view has **Since your last review**: only what changed after you pressed **Mark reviewed**, the default when there is something new. Tick a file as **Viewed** and it stays ticked until that file changes again.
- **file:line links.** A path with a line number in an answer, such as `src/api/reports.py:15`, opens the code view at that line (or offers to open the file in VS Code when it is not in the task's changes).
- **Bug hunt.** **Hunt for bugs** in the code view has the review model (never the one that wrote the code; a cloud one only within the spend cap) read the task's changes for bugs only. Each finding gives the file and line, how bad it is, why it goes wrong and a fix when it has one, and shows under its line in the diff. **Ask the task to fix these** sends them back to the task.
- **Comments teach rules.** Each comment you send on a diff now counts on its own towards suggested rules in Library › Rules, so the same remark made on three tasks is offered as a rule.
- **Diagrams.** A Mermaid diagram in an answer (a ```` ```mermaid ```` block) is drawn as a picture, with its source folded underneath. It is drawn in a locked-down frame on this PC; nothing is fetched from the internet.
- **Whose code survived.** The code view and an epic's Commit log show, per model, the lines it wrote and how many are still there after later steps and your edits.
- **Epic branch graph.** An epic page draws its steps as branches off the base, in the order they ran: merged ones join back, open ones are dashed, a red dot marks a run that failed or was handed back, and each branch opens its step.
- **Work trail.** An epic, and a task with two or more runs, shows one line from your ask through the plan or each run (with its model and how it ended) to your follow-ups.

## 0.48.1 (2026-12-05)

- **Earlier work stays in the Inbox.** The Inbox has a folded **Done** group under Queued: work that ended in the last two weeks, newest first, including an epic's steps, which never showed in To read. Picking a project shows its last 40. Each row says when it ended and which epic it was a step of, and opens to the end of its conversation with **Open task** and **Open epic**. Click **Done** to open or fold it; it remembers.
- **An epic testing its own code no longer asks every time.** An epic's steps run every command in its container (no internet, only the epic's folder), and those commands now go ahead without asking. Your check model still looks at each one and can send it back to you, deletes Forge recognises and words on your harmful list still ask, and each one is logged under Settings › Commands that don't ask. Turn it off for one epic on its Setup (**Commands in its container go ahead without asking**), or for every epic in Settings.
- **Approval cards read the code first.** When a command runs Python, Forge reads it before asking you: the script it names (`python tests/test_tool.py`), the tests a test run picks up, the task's own modules they import, and Python written into the command (`python - <<EOF … EOF`, `python -c "…"`). **The code** row says what it imports, how many tests it has, and quotes each line that deletes files, uses the internet, starts other programs, installs packages or names a place outside the folder, with its line number. A new **Forge's view** line at the top gives a plain recommendation (looks fine, probably fine with what to glance at, or look closer), and the check model is shown what Forge read too.
- **Python in the command is read as Python.** The lines of `python - <<EOF … EOF` are no longer read as dozens of unknown commands, and Python's `del x["a"]` no longer counts as deleting files or as `del` from your harmful list. Text fed to a shell (`bash <<EOF`) is still read line by line as commands. A command longer than 12 lines is folded on the card to its first line.

## 0.48.0 (2026-12-04)

- **Each task starts with a brief.** Before the first step, Forge gives the model a short numbered brief: the memory facts that match the task, up to three finished tasks in the same project with what they found, matching pages from the attached docs, and the last few commits that touched files the task names. The model is asked to cite them as [1], [2], to say so when sources disagree, and then to trust the code and the newest source. A fact that clashes with another one is marked **Careful**. Past tasks stay on this PC: they are not sent to a cloud model. Turn it off, or change how many of each it takes, under `[brief]` in the config.
- **Folded steps can be brought back word for word.** When a long task folds its older steps into a summary, the full text is now kept and indexed. The model gets a `recall_steps` tool to look them up, and when it starts working on something a folded step covered (the same file names, numbers or names), Forge puts that step back in by itself, at most twice a step.
- **See what the model saw.** Under each answer, one line says how much of the task the model actually read (for example **Read 3.1k of 41k tokens**, with a bar when steps were folded), how many folded steps were pulled back, and how many sources were in the brief and looked at along the way. A chip for each source follows (memory, past task, docs, git, file, web page, earlier step), with the brief's numbers, so [2] in the answer matches [2] in the chips. Past tasks and web pages open when clicked.

## 0.47.1 (2026-12-04)

- **See where every task and epic runs.** Each task page, and each epic's Setup, has a **Runs in** badge (green: in a container, amber: only Python in a container, red: on this PC) and a **Where it runs** box: where commands run, the folder it can change, what else it can read, whether it reaches the internet, and what happens if Docker is off (commands stop; they never fall back to the PC). It says why when work runs on the PC, for example Python is off in its freedom.
- **Let an epic read other folders or drives.** An epic's Setup has **Let it read other folders or drives**: list folders such as `C:\` or `D:\Photos`, one per line, and its steps' container can read them but never change them. Inside the container `C:\` is `/read/C`, and the steps are told those paths. Set the epic's Python to off instead when its steps must run programs on the PC itself.
- **Make a folder a git repo.** An epic working in a plain folder has **Make this folder a git repo** in its Setup (and on a step's "Changes in your folder"). It runs `git init` and commits the folder as it is, changing and uploading nothing; steps that start after that each work on their own branch, so you review a diff and merge what you keep. It waits while a step is working in the folder.
- **The tabs stay at the top.** List, Board, Epics, Activity and the other page tabs stay in place while you scroll down a long page.

## 0.47.0 (2026-12-04)

- **Tasks with a container stay in it.** An epic's steps, and any task you give a container, now run every command inside that container (Linux, no internet, only the task's folder), whatever the model asks for: a `winget`, `uv` or `dir D:\` can no longer reach the PC. Other tasks send their `python`, `pip` and `uv` commands to the container too. If the container can't start, the command fails instead of running on the PC. Before, only Python code went to the container and commands always ran on the PC.
- **Clearer approval cards for Python tools.** `uv run --python 3.12 …` is read as the command it runs, `uvx` and `uv tool run` say they download a tool, `python -m py_compile` is a read-only syntax check, and a command bound for the container says so.
- **Honest model sizes.** The Models page sizes each model for the context Forge really gives it on this PC, and Gemma-style models with sliding-window attention are no longer counted several times too big (gemma4:31b said it needed 50 GB). A model bigger than the GPU but within the GPU and RAM together now says **uses RAM too** (slower, and a mixture-of-experts model such as 35b-a3b is marked as running well from RAM) instead of **too big**, which now means it can't run on this PC at all. A second PC's RAM can be given as `ram_gb` on its backend.
- **Ollama starting up no longer stops a task.** When Ollama doesn't answer, a task waits and tries again instead of stopping with "lists no models"; it only asks you when there really are no models, in plain words.
- **Keep or Remove in the Inbox.** Each model the scout tested shows under Needs you with its bench score against your models and what Forge suggests. A model left undecided for a week gets one reminder, and a new monthly look no longer loses models still waiting for your answer.
- **Try a model by name.** Models › Bench has a box for any model `ollama pull` takes, including a Hugging Face GGUF such as `hf.co/unsloth/…:UD-Q4_K_XL`. It is tested on the next night run, or press Try now.
- **Under the hood.** The six largest files left (the API, Forge noticed, the queue worker, the command line, the window's API and schedule plans) are split by topic, the queue's 260-line start loop is broken up, and a check stops new functions over 300 lines.

## 0.46.0 (2026-12-04)

- **Pause an epic, or send it back a step.** The epic page has **Pause the epic** (nothing new starts, running steps pause where they are, Resume carries on) and **Go back to a step**: that step and every one after it run again, told what to do differently, with the option to put the folder back as it was before that step.
- **Tasks stay off your PC's software.** Tasks and the planner are told that the Python container sees only the task's folder, that facts about the PC (such as drive space) come from `system_info`, that repeating work is a Forge schedule, and never to install software on the PC unless asked. A task with no container is told why, and the task page says so.
- **The window no longer stalls when the other PC is off.** Every status update asked the second PC's agent for its GPU reading and waited up to 5 seconds for it. Readings are now fetched in the background: with a PC that does not answer, a status update went from 5 seconds to 6 ms.
- **Plans with small slips are read, not handed back.** A milestone given by name, step numbers counted from 0, written as text or by title, and one requirement given as text are read as meant. What is still wrong is said in plain words.
- **Two windows opening Forge at once can't break the database.** Migrations take the write lock first, so two connections no longer both try to create the same table.
- **One failed request no longer breaks the rest.** If a request crashed while holding a shared lock, every later request touching it failed until Forge restarted. They now carry on.
- **Same task, other models only lists real re-runs** (trials, bake-offs and replays), not a schedule's daily run with the same title.
- **Cloud spend that fails to save shows on the Problems page**, so it can't slip past the spend cap unseen.
- **Security updates** for the libraries that read ZIP, Word, PowerPoint, Excel and PDF files and for the bundled SQLite, after advisories against the old versions.
- **Lighter in the background.** The window checks for changes every 15 seconds while it is hidden or minimised (every 2 while you can see it), and tasks are indexed by status.
- **Under the hood.** File readers moved into their own crate; the tools, the store, the task runner, the API tests and the window's script (6,500 lines) are split into files of a few hundred lines each; the longest functions are broken up. New CI checks: dependency advisories and licences, the oldest supported Rust, CodeQL, a lint and unit tests for the window's script, and monthly dependency updates.

## 0.45.3 (2026-12-04)

- **Plans read as plans.** A planning task's conversation shows its questions (with why, the choices and what Forge assumes if you don't answer), the requirements and the steps, instead of raw JSON. The JSON is still there under **Show the JSON**.
- **A plan waiting for you asks for you.** An epic whose plan waits for your OK is in the Inbox under Needs you, with how many questions to answer and steps to approve, and a button to the epic's page. The planning task says the plan waits for you instead of just "finished", and the waiting count in the sidebar includes it.

## 0.45.2 (2026-12-04)

- **No false "did not shut down cleanly" warning after updates.** A second copy of the service started by the update now stops before it touches anything, the updater starts the service before the tray, and a Windows restart is worded as one.
- **Model scout says what it waits for.** The card explains that Forge downloads the picks itself during the trial hours once the PC is idle, shows the total download size against free disk, shows download progress, and has **Try now** and **Skip** for each waiting model.
- **Web search works without a Brave key.** It searches DuckDuckGo instead, in the browser on this PC when there is one, so models no longer call the tool broken. Settings › Tools inside tasks says which search is used and how to add a key (`forge secrets set brave`).
- **Missing sections are asked for in the run.** A researcher's good answer that lacks a heading is asked once to add it, instead of being handed back.
- **Asks that need the web get it.** An ask with a link, a repository or "look up" gets the research permissions (shown under the ask box); a new `get_repo` tool downloads a public repository for a task to read; **Allow web and run again** on a task that needed the web.
- **Pause, Close and Reopen.** Pause keeps what a task did and Resume (now, tonight or tomorrow) carries on; Close says a conversation is finished; Stop is now Cancel; status words say who a task waits on.
- **The answer grows inside the conversation.** While a task works, what it writes is its reply bubble in the conversation, formatted, instead of a raw Live box above it, with one page scroll.
- **One ask box in the Inbox** for a task, an epic or a schedule, with a task's options folded under one plain line, Hold new tasks as an on/off switch, and Try Forge folded away once used.
- **"Show full answer" stays open** in the Inbox instead of closing again.
- **Ideas to try** on Schedules: eight ready-made schedules (local AI news, Forge repo check, power vs cloud, disk check, what I asked this week, a releases watch, NZ tech news, week wrap-up) to add in one click and remove together. A `forge_activity` tool and drive space in `system_info` support them.
- **This changelog**, used for release notes and What's new.

## 0.45.1 (2026-12-03)

- Archived and stopped epics show as stopped, and archiving stops steps still running.
- Add to an epic in a sentence and its plan grows instead of being replaced.
- No tall "New output" bar on the Inbox after you answer.
- No more flashing console windows from step history or the VS Code button.
- Updates is its own tab in Settings, with a dot when one is out.
- Pages use the whole width of a wide screen.
- This PC › Live use shows use over 1 hour to 30 days: averages, peaks and when, busiest hours of the day.

## 0.45.0 (2026-12-03)

- Better results from local models: the nightly bench, lean tools, a context window sized to the GPU, fixes inside the same run, and a monthly model scout. (#56)

## 0.44.0 (2026-12-03)

- A calmer window: Inbox home with a reading pane, a tidy sidebar, a Board of work by where it runs, a Day timeline on Schedules. (#55)

## 0.43.0 (2026-12-03)

- Connections: link your other tools once, and tell models what they can use. (#54)

## 0.42.0 (2026-12-03)

- Code view: each step's changes, diffs, who wrote each line, undo, compare attempts. (#53)

## 0.41.0 (2026-12-03)

- Smarter schedules: five kinds, runs and outcomes, a week view and tool tracking. (#52)

## 0.40.0 (2026-12-03)

- A map of how differently your models answer, Two minds, and epic model locks. (#51)

## 0.39.0 (2026-12-03)

- Clearer Noticed cards that keep themselves up to date. (#50)

## 0.37.3 (2026-12-03)

- No false unclean-shutdown warning after updates. (#49)

## 0.37.2 (2026-12-01)

- Console windows hidden, epics can be edited, archived and deleted, recommendations optional. (#48)

## 0.37.1 (2026-12-01)

- Fewer asks about harmless commands. (#47)

## 0.37.0 (2026-12-01)

- Commands that don't ask: safe commands go ahead, Always allow, a safety check. (#46)

## 0.36.0 (2026-12-01)

- Epic space: its own folder and container, steps that ask for space, freedom per step. (#43)

## 0.35.0 (2026-12-01)

- The feedback loop: proof before done, look back, wished-for tools, Ask Claude. (#45)

## 0.34.0 (2026-12-01)

- Forge noticed: problems it could solve for you. (#44)

## 0.33.0 (2026-12-01)

- Smarter splitting and a live view. (#42)

## 0.32.0 (2026-12-01)

- Tasks use Forge's schedule tools instead of searching files. (#40)

## 0.31.0 (2026-12-01)

- Approval cards that say why and what the command does. (#41)

## 0.29.0 (2026-12-01)

- Read anything: OCR, Office files, email and recordings. (#39)

## 0.28.0 (2026-12-01)

- Clearer questions with answers to pick. (#38)

## 0.27.0 (2026-12-01)

- Update Forge from inside the window. (#37)

## 0.26.1 (2026-12-01)

- Steps for you in epics fixed, and queued tasks say what they wait for. (#36)

## 0.26.0 (2026-12-01)

- Answer scores from a review model. (#35)

## 0.25.1 (2026-12-01)

- The task stays in view when a conversation outgrows the model's window. (#34)

## 0.25.0 (2026-12-01)

- Measure and compare: prompt A/B tests, a metrics page, cloud fallback for pictures. (#33)

## 0.24.0 (2026-12-01)

- Memory on your other PCs. (#32)

## 0.23.0 (2026-12-01)

- More tools inside tasks: your MCP servers, coding agents, a second opinion on approvals. (#31)

## 0.22.0 (2026-11-30)

- Memory that keeps itself right. (#30)

## 0.21.0 (2026-11-30)

- Tidier git work: squash merge, branch cleanup, `.forgeignore`. (#29)

## 0.20.0 (2026-11-30)

- Tasks as conversations. (#28)

## 0.19.0 (2026-11-30)

- A docs library for models to search. (#27)

## 0.18.0 (2026-11-30)

- Safer power tools: keys by placeholder, undo without git, code mode. (#26)

## 0.17.0 (2026-11-30)

- Work with other tools: Forge as an MCP server, Claude Code and Codex session costs. (#25)

## 0.16.0 (2026-11-30)

- See the work: an Activity page, numbered epic steps, steps that split. (#24)

## 0.15.0 (2026-11-30)

- Everyday polish. (#23)

## 0.14.0 (2026-11-30)

- Small models finish cleanly. (#22)

## 0.13.0 (2026-11-30)

- The right model for each task. (#21)

## 0.12.0 (2026-11-30)

- Helpers for small models: a code map, @role, TASKS.md. (#20)

## 0.11.0 (2026-11-30)

- Memory you can trust. (#19)

## 0.10.0 (2026-11-30)

- Epics that finish on their own. (#18)

## 0.9.0 (2026-11-30)

- A mockup studio. (#17)

## 0.8.0 (2026-11-30)

- Projects and priority. (#16)

## 0.7.0 (2026-11-30)

- A second PC, Gemini, and schedules. (#15)

## 0.6.1 (2026-11-30)

- Shows when a run waits for you and carries on when run again; asking and assumptions, notifications, Try Forge. (#13, #14)

## 0.6.0 (2026-11-30)

- Model management. (#12)

## 0.5.0 (2026-11-30)

- Everyday tools, costs, Python containers, change review and the tray icon; costs in your own currency. (#10, #11)

## 0.4.0 (2026-11-30)

- Planned epics, capped cloud fallback, and staying out of the PC's way. (#8, #9)
