//! `forge top`: a live dashboard in the terminal. It shows the GPUs (this
//! PC and any agents), what is running with its latest output, what waits
//! for you, and the scorecards; approvals can be answered from here.
//!
//! Keys: ↑/↓ pick an approval, a allows, d refuses, s shows scores, q quits.

use std::time::{Duration, Instant};

use anyhow::Result;
use forge_core::backend::ForgeConfig;
use forge_core::store::Score;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use serde_json::Value;

use crate::commands::api;

/// What the dashboard shows.
#[derive(Default)]
pub struct View {
    pub status: Option<Value>,
    pub error: Option<String>,
    pub scores: Vec<Score>,
    pub show_scores: bool,
    pub selected: usize,
    pub message: String,
}

impl View {
    fn approvals(&self) -> Vec<Value> {
        self.status
            .as_ref()
            .and_then(|s| s["pending_approvals"].as_array().cloned())
            .unwrap_or_default()
    }
}

pub async fn run(cfg: &ForgeConfig) -> Result<()> {
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, cfg).await;
    ratatui::restore();
    result
}

async fn event_loop(terminal: &mut ratatui::DefaultTerminal, cfg: &ForgeConfig) -> Result<()> {
    let mut view = View::default();
    let mut last = Instant::now() - Duration::from_secs(10);
    loop {
        if last.elapsed() >= Duration::from_secs(1) {
            match api(cfg, reqwest::Method::GET, "/api/status", None).await {
                Ok(s) => {
                    view.status = Some(s);
                    view.error = None;
                }
                Err(e) => view.error = Some(format!("{e:#}")),
            }
            if let Ok(store) = forge_core::Store::open(&forge_core::config::db_path()?) {
                view.scores = store.scorecards(None).unwrap_or_default();
            }
            let n = view.approvals().len();
            if view.selected >= n {
                view.selected = n.saturating_sub(1);
            }
            last = Instant::now();
        }
        terminal.draw(|f| draw(f, &view))?;
        if event::poll(Duration::from_millis(200))? {
            if let Event::Key(k) = event::read()? {
                if k.kind != KeyEventKind::Press {
                    continue;
                }
                match k.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('s') => view.show_scores = !view.show_scores,
                    KeyCode::Up => view.selected = view.selected.saturating_sub(1),
                    KeyCode::Down => view.selected += 1,
                    KeyCode::Char(c @ ('a' | 'd')) => {
                        if let Some(a) = view.approvals().get(view.selected) {
                            let id = a["id"].as_i64().unwrap_or(0);
                            let allow = c == 'a';
                            view.message = match api(
                                cfg,
                                reqwest::Method::POST,
                                &format!("/api/approvals/{id}"),
                                Some(serde_json::json!({"allow": allow})),
                            )
                            .await
                            {
                                Ok(_) => format!(
                                    "{} approval #{id}",
                                    if allow { "Allowed" } else { "Refused" }
                                ),
                                Err(e) => format!("#{id}: {e:#}"),
                            };
                            last = Instant::now() - Duration::from_secs(10);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Draw the whole screen. Kept free of I/O so it can be tested.
pub fn draw(f: &mut Frame, v: &View) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(gpu_rows(v) as u16 + 2),
            Constraint::Min(8),
            Constraint::Length(1),
        ])
        .split(f.area());
    draw_gpus(f, rows[0], v);
    if v.show_scores {
        draw_scores(f, rows[1], v);
    } else {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(rows[1]);
        draw_running(f, cols[0], v);
        draw_waiting(f, cols[1], v);
    }
    let help = if let Some(e) = &v.error {
        Span::styled(format!(" {e}"), Style::default().fg(Color::Red))
    } else if !v.message.is_empty() {
        Span::raw(format!(" {}", v.message))
    } else {
        Span::styled(
            " ↑↓ pick  a allow  d refuse  s scores  q quit",
            Style::default().fg(Color::DarkGray),
        )
    };
    f.render_widget(Paragraph::new(Line::from(help)), rows[2]);
}

struct GpuRow {
    label: String,
    used: u64,
    total: u64,
    util: Option<u64>,
}

fn gpu_list(v: &View) -> Vec<GpuRow> {
    let Some(s) = &v.status else {
        return Vec::new();
    };
    let row = |place: &str, g: &Value| GpuRow {
        label: format!("{place} {}", g["name"].as_str().unwrap_or("GPU")),
        used: g["vram_used_mb"].as_u64().unwrap_or(0),
        total: g["vram_total_mb"].as_u64().unwrap_or(0),
        util: g["util_percent"].as_u64(),
    };
    let mut out: Vec<GpuRow> = s["gpus"]
        .as_array()
        .map(|a| a.iter().map(|g| row("this PC", g)).collect())
        .unwrap_or_default();
    for a in s["agents"].as_array().cloned().unwrap_or_default() {
        let name = a["backend"].as_str().unwrap_or("agent").to_string();
        for g in a["report"]["gpus"].as_array().cloned().unwrap_or_default() {
            out.push(row(&name, &g));
        }
    }
    out
}

fn gpu_rows(v: &View) -> usize {
    gpu_list(v).len().max(1)
}

fn draw_gpus(f: &mut Frame, area: Rect, v: &View) {
    let block = Block::default().borders(Borders::ALL).title(format!(
        " Forge {} ",
        v.status
            .as_ref()
            .and_then(|s| s["version"].as_str())
            .unwrap_or("")
    ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let gpus = gpu_list(v);
    if gpus.is_empty() {
        f.render_widget(
            Paragraph::new("No GPU readings (NVIDIA driver not found)"),
            inner,
        );
        return;
    }
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints(vec![Constraint::Length(1); gpus.len()])
        .split(inner);
    for (g, r) in gpus.iter().zip(parts.iter()) {
        let ratio = if g.total > 0 {
            (g.used as f64 / g.total as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let label = format!(
            "{}  {:.1}/{:.1} GB{}",
            g.label,
            g.used as f64 / 1024.0,
            g.total as f64 / 1024.0,
            g.util.map(|u| format!("  {u}% busy")).unwrap_or_default()
        );
        f.render_widget(
            Gauge::default()
                .gauge_style(Style::default().fg(if ratio > 0.9 {
                    Color::Red
                } else {
                    Color::Cyan
                }))
                .ratio(ratio)
                .label(label),
            *r,
        );
    }
}

fn draw_running(f: &mut Frame, area: Rect, v: &View) {
    let running = v
        .status
        .as_ref()
        .and_then(|s| s["running"].as_array().cloned())
        .unwrap_or_default();
    let queued = v
        .status
        .as_ref()
        .map(|s| s["queued"].clone())
        .unwrap_or(Value::Null);
    let block = Block::default().borders(Borders::ALL).title(format!(
        " Running {}  ·  queued {} ",
        running.len(),
        queued
    ));
    let mut lines: Vec<Line> = Vec::new();
    if running.is_empty() {
        lines.push(Line::styled(
            "Nothing running.",
            Style::default().fg(Color::DarkGray),
        ));
    }
    for r in &running {
        lines.push(Line::from(vec![
            Span::styled(
                format!("#{} ", r["task_id"]),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(r["title"].as_str().unwrap_or("").to_string()),
            Span::styled(
                format!(
                    "  {} / {}",
                    r["backend"].as_str().unwrap_or(""),
                    r["model"].as_str().unwrap_or("")
                ),
                Style::default().fg(Color::DarkGray),
            ),
        ]));
        let live = r["live"].as_str().unwrap_or("");
        let tail: Vec<&str> = live.lines().rev().take(8).collect();
        for l in tail.into_iter().rev() {
            lines.push(Line::styled(
                format!("  {l}"),
                Style::default().fg(Color::Gray),
            ));
        }
    }
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_waiting(f: &mut Frame, area: Rect, v: &View) {
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(area);
    let approvals = v.approvals();
    let items: Vec<ListItem> = approvals
        .iter()
        .map(|a| {
            ListItem::new(vec![
                Line::from(format!(
                    "#{} task {}: {}",
                    a["id"],
                    a["task_id"],
                    a["action"].as_str().unwrap_or("")
                )),
                Line::styled(
                    format!("  {}", a["reason"].as_str().unwrap_or("")),
                    Style::default().fg(Color::DarkGray),
                ),
            ])
        })
        .collect();
    let mut state = ListState::default();
    if !items.is_empty() {
        state.select(Some(v.selected.min(items.len() - 1)));
    }
    f.render_stateful_widget(
        List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" Approvals {} ", approvals.len())),
            )
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
        parts[0],
        &mut state,
    );
    let waiting = v
        .status
        .as_ref()
        .and_then(|s| s["waiting"].as_array().cloned())
        .unwrap_or_default();
    let mut lines: Vec<Line> = waiting
        .iter()
        .map(|t| {
            Line::from(format!(
                "#{} {}",
                t["id"],
                t["title"].as_str().unwrap_or("")
            ))
        })
        .collect();
    if let Some(u) = v
        .status
        .as_ref()
        .and_then(|s| s["update_available"]["version"].as_str())
    {
        lines.push(Line::styled(
            format!("Forge {u} is available: forge update"),
            Style::default().fg(Color::Yellow),
        ));
    }
    f.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" Waiting for you {} ", waiting.len())),
        ),
        parts[1],
    );
}

fn draw_scores(f: &mut Frame, area: Rect, v: &View) {
    let mut lines = vec![Line::styled(
        format!(
            "{:<14} {:<28} {:<10} {:>5} {:>6} {:>7}",
            "KIND", "MODEL", "BACKEND", "RUNS", "DONE", "TOK/S"
        ),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    for s in &v.scores {
        lines.push(Line::from(format!(
            "{:<14} {:<28} {:<10} {:>5} {:>5.0}% {:>7}",
            crate::truncate(&s.key, 14),
            crate::truncate(&s.model, 28),
            crate::truncate(&s.backend, 10),
            s.runs,
            100.0 * s.done as f64 / s.runs.max(1) as f64,
            s.tokens_per_second
                .map(|t| format!("{t:.1}"))
                .unwrap_or_else(|| "-".into())
        )));
    }
    if v.scores.is_empty() {
        lines.push(Line::from("No scores yet."));
    }
    f.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Scores (s to go back) "),
        ),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use serde_json::json;

    fn screen(v: &View) -> String {
        let mut t = Terminal::new(TestBackend::new(110, 30)).unwrap();
        t.draw(|f| draw(f, v)).unwrap();
        let buf = t.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn the_dashboard_shows_gpus_work_and_approvals() {
        let v = View {
            status: Some(json!({
                "version": "0.2.0",
                "gpus": [{"name": "RTX 5090", "vram_used_mb": 20480, "vram_total_mb": 32768, "util_percent": 87}],
                "agents": [{"backend": "office-pc", "report": {"gpus": [{"name": "RTX 2080", "vram_used_mb": 1024, "vram_total_mb": 8192}]}}],
                "running": [{"task_id": 7, "title": "Add a verbose flag", "backend": "main-pc", "model": "qwen3-coder:30b", "live": "Reading src/main.rs\n[tool] run_command"}],
                "queued": 2,
                "waiting": [{"id": 9, "title": "Approve the design: Settings"}],
                "pending_approvals": [{"id": 4, "task_id": 7, "action": "run `cargo publish`", "reason": "not a listed command"}],
                "update_available": {"version": "0.3.0"}
            })),
            ..Default::default()
        };
        let s = screen(&v);
        for want in [
            "Forge 0.2.0",
            "this PC RTX 5090",
            "office-pc RTX 2080",
            "Add a verbose flag",
            "[tool] run_command",
            "queued 2",
            "#4 task 7: run `cargo publish`",
            "Approve the design",
            "Forge 0.3.0 is available",
        ] {
            assert!(s.contains(want), "missing {want:?} in\n{s}");
        }
    }
}
