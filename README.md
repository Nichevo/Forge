# Forge

Forge is a Windows-first companion app for running local AI models through [Ollama](https://ollama.com).
It is not another chat app: it is a job runner that keeps your GPU busy on small, checked tasks,
picks the best local model for each kind of task, and escalates to a cloud API only when local models can't cope.

Planned pieces:

- `forged`, a background daemon that owns the GPU queue and scheduler
- `forge`, a CLI and terminal UI
- a desktop app (Tauri) with a tray icon

Status: Phase 0 (skeleton). See the roadmap below.

## Try it (Phase 0)

You need [Rust](https://rustup.rs) and Ollama running locally.

```powershell
cargo build --release
.\target\release\forge.exe status            # GPU, VRAM, RAM and loaded models
.\target\release\forge.exe models            # installed models
.\target\release\forge.exe task add "Write a haiku about VRAM" --spec "Three lines." -p demo
.\target\release\forge.exe run 1 --model qwen3:8b --ctx 32768
.\target\release\forge.exe ask "Explain KV cache in two sentences" --model qwen3:8b
.\target\release\forge.exe runs              # past runs with tokens/s
```

Each CI run on Windows also builds `forge.exe` and attaches it to the workflow run as a download.

Settings:

| Variable | Meaning | Default |
| --- | --- | --- |
| `OLLAMA_HOST` | Ollama address | `http://127.0.0.1:11434` |
| `FORGE_MODEL` | Model used when a task has none and `--model` is not given | none |
| `FORGE_HOME` | Where the database lives | `%APPDATA%\Forge\data` on Windows |

GPU readings use NVIDIA's NVML, which ships with the driver. Without it, everything else still works.

## Roadmap

| Phase | Scope | Gate |
| --- | --- | --- |
| 0 Skeleton | Cargo workspace, Ollama client, SQLite store, `forge run` on one task, GPU and RAM readout | One task runs end to end from the CLI and its run is stored |
| 1 Daemon and queue | Daemon, task queue, git worktree per task, permission harness, check command, retries, GPU history | 10 small tasks finish unattended overnight |
| 2 Terminal UI, schedules, router | ratatui dashboard, cron windows, model registry, scorecards, bake-offs | The router picks models from measured results |
| 3 Splitting, prompts, escalation | Planner, handoff notes, versioned prompts, capped cloud escalation, morning report | An epic is split and completed overnight |
| 4 Desktop app | Tauri window, diff review, charts, notifications, installer | Daily use without opening a terminal |
