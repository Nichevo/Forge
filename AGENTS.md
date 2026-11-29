# Notes for AI agents and contributors

## Rules

- Never add personal details to this repository: no names, email addresses, usernames, machine names or local paths that identify a person. This applies to code, docs, test data, commit messages and pull request text.
- Use the generic git identity configured for the repo when committing.

## Layout

- `crates/forge-core`: library shared by every front end.
  - Model servers: backends (`backend.rs`: named places to run, from `forge.toml`), shared chat and tool-call types (`chat.rs`), Ollama client (`ollama.rs`), OpenAI-compatible client (`openai.rs`).
  - Running tasks: task runner and event log replay (`runner.rs`), tools (`tools.rs`), permission profiles and the guard (`permissions.rs`), git worktrees and checks (`workspace.rs`), second-model review (`review.rs`), headless browser (`browser.rs`).
  - Everything else: SQLite store (`store.rs`), secrets and redaction (`secrets.rs`), cron schedules (`schedule.rs`), GPU/RAM monitor (`monitor.rs`), settings (`config.rs`).
- `crates/forge-daemon`: the background service (`forged`): queue worker and scheduler (`worker.rs`), HTTP API (`api.rs`), device tokens (`auth.rs`).
- `crates/forge-cli`: the `forge` binary. Commands that talk to the service live in `commands.rs`.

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
- Releases: bump `version` in the root `Cargo.toml`, merge, then push a tag `v<version>`; `.github/workflows/release.yml` builds the zips and `SHA256SUMS` that `forge update` installs. Never write the repository's owner into the code; builds get it from `FORGE_UPDATE_REPO`.
- Database changes go in a new migration in `store.rs`; bump `SCHEMA_VERSION`.
- User-facing messages say what went wrong and what to do next.
