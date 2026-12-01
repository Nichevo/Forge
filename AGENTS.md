# Notes for AI agents and contributors

## Rules

- Never add personal details to this repository: no names, email addresses, usernames, machine names or local paths that identify a person. This applies to code, docs, test data, commit messages and pull request text.
- Use the generic git identity configured for the repo when committing.

## Layout

- `crates/forge-core`: library shared by every front end.
  - Model servers: backends (`backend.rs`: named places to run, from `forge.toml`), shared chat and tool-call types (`chat.rs`), Ollama client (`ollama.rs`), OpenAI-compatible client (`openai.rs`), Anthropic Messages API client (`anthropic.rs`).
  - Running tasks: task runner and event log replay, nudging a model that stops short, folding older steps into a summary when the context fills, and giving up honestly (`runner.rs`), tools, including handing work to Aider or opencode (`tools.rs`), your MCP servers as task tools (`mcp_client.rs`), a local model's second opinion on approvals (`screen.rs`), what an action needing approval does, in plain words, and the model's reason (`explain.rs`), commands that go ahead without asking by your rules, and their log (`allow.rs`), permission profiles and the guard (`permissions.rs`), `.forgeignore` patterns (`forgeignore.rs`), git worktrees, checks, change review, squash merges and task branch cleanup (`workspace.rs`), copies kept to undo changes in folders without git (`snapshot.rs`), everyday tools such as time and sums (`everyday.rs`), Python in Docker containers (`sandbox.rs`), second-model review (`review.rs`), answer scores from a review model, quality against cost and speed (`grading.rs`), the feedback loop inside a task: proof before done, the guessed check, last-try notes, tool gaps and wishes, Ask Claude (`feedback.rs`), the weekly look back over past tasks, its fixes and replays (`lookback.rs`), headless browser and browser actions over the DevTools protocol (`browser.rs`), run walkthroughs and their "Not checked" list (`walkthrough.rs`).
  - Choosing and organising work: model registry and router (`router.rs`), the skill a task needs, model reputations and the avoid list (`reputation.rs`), installed models, GPU fit counting the context window, trials and removal suggestions (`models.rs`), roles and playbooks (`roles.rs`), rules every task follows, and rules suggested from repeated corrections (`rules.rs`), the planner and epics (`planner.rs`), steps that split into child steps (side by side, with their own role and model), split proposals that wait for you, tasks that become epics, and outline numbers (`steps.rs`), the epic supervisor: retries, re-plans, final check (`epics.rs`), where a task's files live, an epic's own folder and `ask_for_space` (`space.rs`), plans as a TASKS.md (`tasks_md.rs`), the code map for tasks (`repomap.rs`), versioned prompts and their A/B tests (`prompts.rs`), questions for the person with answers to pick and a recommended one (`question.rs`), cloud prices, spend caps and escalation (`cloud.rs`), run costs and benchmarks (`costs.rs`), the morning report (`report.rs`).
  - Memory, images and other PCs: private Markdown memory with three privacy levels, stale checks and clashes to settle (`memory.rs`), the memory MCP server (`memory_server.rs`), sync between your PCs (`memory_sync.rs`), ComfyUI images, and cloud pictures when it is off (`images.rs`), GPU agent report (`agent.rs`), self-update (`update.rs`), Claude Code and Codex sessions read from their logs, with their cost at API prices (`sessions.rs`), the docs library: doc packs, their search index and which work uses them (`docs.rs`), reading files of every kind for tasks and the docs library: Office, CSV, email, ZIP, PDF (`reading.rs`), OCR of scans and pictures and the vision-model fallback (`ocr.rs`), and transcribing recordings with whisper.cpp (`transcribe.rs`).
  - Everything else: SQLite store (`store.rs`), backups (`backup.rs`), secrets and redaction (`secrets.rs`), starting background programs without a console window (`quiet.rs`: call `.no_window()` on every `Command` the service runs), cron schedules, and times from plain words (`schedule.rs`), which queued task starts next (`queue.rs`), mockup versions (`mockups.rs`), GPU/RAM monitor (`monitor.rs`), PC readings, the `[limits]` checks and stepping aside (`resources.rs`), the failure log, crash records and diagnostics (`problems.rs`), Forge noticed: the nightly look for problems Forge could solve, its sources, findings and what you taught it (`noticed.rs`), and watching your day (`noticed/day.rs`), settings (`config.rs`).
- `crates/forge-daemon`: the background service (`forged`): queue worker and scheduler (`worker.rs`), HTTP API (`api.rs`), device tokens (`auth.rs`), pairing by QR code over Tailscale (`pairing.rs`), Forge's MCP server for Claude Code and other clients (`mcp.rs`, run by `forge mcp`), GPU agent for a second PC (`agent.rs`), the Forge window's page (`ui.rs` and `ui/`, plain HTML, CSS and JavaScript with no build step) and its API (`gui_api.rs`, and `plan_api.rs` for epics, prompts, spend, costs, the report, stepping aside and problems; `sandbox_api.rs` for containers; `review_api.rs` for a task's changes; `models_api.rs` for downloading, trying and removing models; `try_api.rs` for the Try Forge test asks on Home; `schedule_api.rs` for schedules, run later and quiet hours; `projects_api.rs` for the projects overview, project settings, moving a task and Do this next; `mockups_api.rs` for the mockup studio; `docs_api.rs` for the docs library; `reading_api.rs` for Settings › Reading files; `memory_api.rs` for memory keys, the read log, sync and the memory server over HTTP; `metrics.rs` for Prometheus's /metrics; `grading_api.rs` for answer scores and the loop that scores them; `noticed_api.rs` for Forge noticed: the nightly look, the once-a-minute watch and the Noticed page; `feedback_api.rs` for the Look back page, the Ask Claude card and the weekly look back loop), opening the window (`desktop.rs`, binary `forge-desktop`), and the Windows tray icon (`tray.rs`).
- `crates/forge-cli`: the `forge` binary. Commands that talk to the service live in `commands.rs`; also `memory_cmd.rs` (memory and its MCP server), `phase2.rs` (roles, scores, images, walkthroughs), `phase3.rs` (plan, epics, prompts, escalate, spend, report, problems, diagnostics), `models_cmd.rs` (`forge models` subcommands), `top.rs` (dashboard), `update.rs`.

## Checks

Run before every commit:

```
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all
```

Tests must not need a real Ollama or GPU. Use the fake server pattern in `crates/forge-core/tests/run_task.rs`. Tests that need Docker (`crates/forge-core/tests/sandbox.rs`) skip themselves when it is not running. Check Windows-only code (`tray.rs`) with `cargo clippy --target x86_64-pc-windows-gnu`.

## Conventions

- Nothing outside `ollama.rs`, `openai.rs` and `backend.rs` may depend on a specific model server. Go through `Backend`.
- Every tool call goes through `permissions::Guard` before it runs. Never add a tool that bypasses it, and never log or return a secret's value; use `Secrets::redact`.
- Windows first: paths via `std::path`, no shell-specific assumptions, NVML is optional at runtime.
- Releases: bump `version` in the root `Cargo.toml`, merge, then publish a release with tag `v<version>` on GitHub (or push that tag); `.github/workflows/release.yml` builds the zips and `SHA256SUMS` that `forge update` installs. Never write the repository's owner into the code; builds get it from `FORGE_UPDATE_REPO`.
- The window's JavaScript builds every element with DOM calls and `textContent`, never `innerHTML`: task output comes from models and web pages.
- `installer/forge.iss` is the Inno Setup script CI builds into `Forge-Setup-<version>.exe`.
- Memory is private: it must never be written inside a project folder or committed to this repository, and keys or secrets are never stored in it.
- Database changes go in a new migration in `store.rs`; bump `SCHEMA_VERSION`.
- User-facing messages say what went wrong and what to do next.
