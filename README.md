# Forge

Forge is a Windows-first companion app for running local AI models through [Ollama](https://ollama.com).
It is not another chat app: it is a job runner that keeps your GPU busy on small, checked tasks,
picks the best local model for each kind of task, and escalates to a cloud API only when local models can't cope.

Planned pieces:

- `forged`, a background daemon that owns the GPU queue and scheduler
- `forge`, a CLI and terminal UI
- a desktop app (Tauri) with a tray icon

Status: early development. See the roadmap below.

## Roadmap

| Phase | Scope | Gate |
| --- | --- | --- |
| 0 Skeleton | Cargo workspace, Ollama client, SQLite store, `forge run` on one task, GPU and RAM readout | One task runs end to end from the CLI and its run is stored |
| 1 Daemon and queue | Daemon, task queue, git worktree per task, permission harness, check command, retries, GPU history | 10 small tasks finish unattended overnight |
| 2 Terminal UI, schedules, router | ratatui dashboard, cron windows, model registry, scorecards, bake-offs | The router picks models from measured results |
| 3 Splitting, prompts, escalation | Planner, handoff notes, versioned prompts, capped cloud escalation, morning report | An epic is split and completed overnight |
| 4 Desktop app | Tauri window, diff review, charts, notifications, installer | Daily use without opening a terminal |
