# Notes for AI agents and contributors

## Rules

- Never add personal details to this repository: no names, email addresses, usernames, machine names or local paths that identify a person. This applies to code, docs, test data, commit messages and pull request text.
- Use the generic git identity configured for the repo when committing.

## Layout

- `crates/forge-core`: library shared by every front end. Backends (`backend.rs`: named places to run, from `forge.toml`), shared chat types (`chat.rs`), Ollama client (`ollama.rs`), OpenAI-compatible client (`openai.rs`), SQLite store (`store.rs`), GPU/RAM monitor (`monitor.rs`), task runner (`runner.rs`), settings (`config.rs`).
- `crates/forge-cli`: the `forge` binary.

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

- Windows first: paths via `std::path`, no shell-specific assumptions, NVML is optional at runtime.
- Database changes go in a new migration in `store.rs`; bump `SCHEMA_VERSION`.
- User-facing messages say what went wrong and what to do next.
