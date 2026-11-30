# Notes for AI agents and contributors

## Rules

- Never add personal details to this repository: no names, email addresses, usernames, machine names or local paths that identify a person. This applies to code, docs, test data, commit messages and pull request text.
- Use the generic git identity configured for the repo when committing.

## Layout

- `crates/forge-core`: library shared by every front end.
  - Model servers: backends (`backend.rs`: named places to run, from `forge.toml`), shared chat and tool-call types (`chat.rs`), Ollama client (`ollama.rs`), OpenAI-compatible client (`openai.rs`).
  - Running tasks: task runner and event log replay (`runner.rs`), tools (`tools.rs`), permission profiles and the guard (`permissions.rs`), git worktrees and checks (`workspace.rs`), second-model review (`review.rs`), headless browser (`browser.rs`), run walkthroughs (`walkthrough.rs`).
  - Choosing and organising work: model registry and router (`router.rs`), roles and playbooks (`roles.rs`).
  - Memory, images and other PCs: private Markdown memory (`memory.rs`), ComfyUI images (`images.rs`), GPU agent report (`agent.rs`), self-update (`update.rs`).
  - Everything else: SQLite store (`store.rs`), secrets and redaction (`secrets.rs`), cron schedules (`schedule.rs`), GPU/RAM monitor (`monitor.rs`), PC readings and the `[limits]` checks (`resources.rs`), settings (`config.rs`).
- `crates/forge-daemon`: the background service (`forged`): queue worker and scheduler (`worker.rs`), HTTP API (`api.rs`), device tokens (`auth.rs`), GPU agent for a second PC (`agent.rs`), the Forge window's page (`ui.rs` and `ui/`, plain HTML, CSS and JavaScript with no build step) and its API (`gui_api.rs`), and opening the window (`desktop.rs`, binary `forge-desktop`).
- `crates/forge-cli`: the `forge` binary. Commands that talk to the service live in `commands.rs`; also `memory_cmd.rs` (memory and its MCP server), `phase2.rs` (roles, scores, images, walkthroughs), `top.rs` (dashboard), `update.rs`.

## Checks

Run before every commit:

```
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all
```

Tests must not need a real Ollama or GPU. Use the fake server pattern in `crates/forge-core/tests/run_task.rs`.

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
