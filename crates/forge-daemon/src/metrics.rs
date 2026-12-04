//! `/metrics`: Forge's numbers in Prometheus's text format, for Grafana or
//! any other dashboard. It takes a metrics key (`forge devices metrics-key`),
//! which opens nothing else, or a device token.

use forge_core::Locked;
use std::fmt::Write;
use std::sync::Arc;

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};

use crate::api::ApiError;
use crate::Shared;

/// Builds the text, one metric family at a time.
#[derive(Default)]
struct Out(String);

impl Out {
    fn family(&mut self, name: &str, kind: &str, help: &str) {
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
    }

    fn value(&mut self, name: &str, labels: &[(&str, &str)], v: f64) {
        let labels: Vec<String> = labels
            .iter()
            .map(|(k, v)| {
                format!(
                    "{k}=\"{}\"",
                    v.replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('\n', " ")
                )
            })
            .collect();
        let l = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{}}}", labels.join(","))
        };
        let _ = writeln!(self.0, "{name}{l} {v}");
    }

    fn one(&mut self, name: &str, kind: &str, help: &str, v: f64) {
        self.family(name, kind, help);
        self.value(name, &[], v);
    }

    /// A family from a grouping query whose columns are the labels, then
    /// the value.
    fn groups(
        &mut self,
        store: &forge_core::Store,
        name: &str,
        kind: &str,
        help: &str,
        labels: &[&str],
        sql: &str,
    ) -> anyhow::Result<()> {
        self.family(name, kind, help);
        for (vals, v) in store.metric_groups(sql)? {
            let pairs: Vec<(&str, &str)> = labels
                .iter()
                .copied()
                .zip(vals.iter().map(String::as_str))
                .collect();
            self.value(name, &pairs, v);
        }
        Ok(())
    }
}

pub async fn metrics(
    State(shared): State<Arc<Shared>>,
    headers: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let device = shared
        .store()?
        .device_for_token(&crate::auth::hash_token(token))?
        .is_some();
    if !device {
        let key = crate::memory_api::key_for(&shared, &headers)?;
        if key.access != "metrics" {
            return Err(ApiError(
                axum::http::StatusCode::FORBIDDEN,
                "this key is not for metrics".into(),
            ));
        }
    }
    let mut o = Out::default();
    o.family("forge_info", "gauge", "Forge's version.");
    o.value("forge_info", &[("version", env!("CARGO_PKG_VERSION"))], 1.0);
    {
        let store = shared.store()?;
        o.groups(
            &store,
            "forge_tasks",
            "gauge",
            "Tasks by status and project.",
            &["status", "project"],
            "SELECT t.status, p.name, COUNT(*) FROM tasks t JOIN projects p ON p.id = t.project_id GROUP BY 1, 2",
        )?;
        o.groups(
            &store,
            "forge_runs_total",
            "counter",
            "Finished runs by outcome, backend and model.",
            &["outcome", "backend", "model"],
            "SELECT COALESCE(outcome, status), COALESCE(backend, ''), model, COUNT(*) FROM runs WHERE finished_at IS NOT NULL GROUP BY 1, 2, 3",
        )?;
        o.groups(
            &store,
            "forge_tokens_total",
            "counter",
            "Tokens read and written by models, by backend and model.",
            &["backend", "model", "direction"],
            "SELECT COALESCE(backend, ''), model, 'in', SUM(prompt_tokens) FROM runs GROUP BY 1, 2
             UNION ALL SELECT COALESCE(backend, ''), model, 'out', SUM(completion_tokens) FROM runs GROUP BY 1, 2",
        )?;
        o.groups(
            &store,
            "forge_run_seconds_total",
            "counter",
            "Time models spent on runs, by backend and model.",
            &["backend", "model"],
            "SELECT COALESCE(backend, ''), model, SUM(total_ms) / 1000.0 FROM runs WHERE total_ms IS NOT NULL GROUP BY 1, 2",
        )?;
        o.groups(
            &store,
            "forge_cloud_spend_usd_total",
            "counter",
            "US dollars spent on cloud models, by model.",
            &["model"],
            "SELECT model, SUM(usd) FROM spend GROUP BY 1",
        )?;
        o.one(
            "forge_approvals_pending",
            "gauge",
            "Actions waiting for your OK.",
            store
                .list_approvals(Some(forge_core::store::ApprovalStatus::Pending))?
                .len() as f64,
        );
        o.groups(
            &store,
            "forge_memory_reads_total",
            "counter",
            "Times other tools and PCs read memory, by reader and action.",
            &["reader", "action"],
            "SELECT reader, action, COUNT(*) FROM memory_reads GROUP BY 1, 2",
        )?;
        if let Ok(mem) = shared.env.memory(&store) {
            o.family(
                "forge_memory_facts",
                "gauge",
                "Remembered facts by status and privacy.",
            );
            let mut counts: std::collections::BTreeMap<(String, String), f64> = Default::default();
            for f in mem.all().unwrap_or_default() {
                *counts
                    .entry((f.status.as_str().into(), f.privacy.as_str().into()))
                    .or_default() += 1.0;
            }
            for ((st, pr), n) in counts {
                o.value(
                    "forge_memory_facts",
                    &[("status", &st), ("privacy", &pr)],
                    n,
                );
            }
        }
    }
    o.one(
        "forge_tasks_running",
        "gauge",
        "Tasks running now.",
        shared.running.locked().len() as f64,
    );
    if let Some(r) = shared.reading() {
        o.one(
            "forge_cpu_percent",
            "gauge",
            "CPU use of the whole PC, 0 to 100.",
            r.cpu_percent as f64,
        );
        o.one(
            "forge_ram_used_bytes",
            "gauge",
            "Memory in use on the PC.",
            r.ram_used_mb as f64 * 1048576.0,
        );
        o.one(
            "forge_ram_total_bytes",
            "gauge",
            "Memory on the PC.",
            r.ram_total_mb as f64 * 1048576.0,
        );
        o.one(
            "forge_network_down_bytes_per_second",
            "gauge",
            "Download speed of the whole PC.",
            r.net_down_kbps * 1000.0,
        );
        o.one(
            "forge_network_up_bytes_per_second",
            "gauge",
            "Upload speed of the whole PC.",
            r.net_up_kbps * 1000.0,
        );
        if let Some(d) = r.disk_free_mb {
            o.one(
                "forge_disk_free_bytes",
                "gauge",
                "Free space on the drive with Forge's data.",
                d as f64 * 1048576.0,
            );
        }
        o.one(
            "forge_process_ram_bytes",
            "gauge",
            "Memory used by Forge's own programs.",
            r.forge.ram_mb as f64 * 1048576.0,
        );
        o.one(
            "forge_model_server_ram_bytes",
            "gauge",
            "Memory used by the model server on this PC.",
            r.model_server.ram_mb as f64 * 1048576.0,
        );
        let gpu = |o: &mut Out,
                   name: &str,
                   help: &str,
                   f: &dyn Fn(&forge_core::monitor::GpuSnapshot) -> Option<f64>| {
            o.family(name, "gauge", help);
            for g in &r.gpus {
                if let Some(v) = f(g) {
                    let i = g.index.to_string();
                    o.value(name, &[("gpu", &i), ("name", &g.name)], v);
                }
            }
        };
        gpu(
            &mut o,
            "forge_gpu_memory_used_bytes",
            "GPU memory in use.",
            &|g| Some(g.vram_used_mb as f64 * 1048576.0),
        );
        gpu(
            &mut o,
            "forge_gpu_memory_total_bytes",
            "GPU memory.",
            &|g| Some(g.vram_total_mb as f64 * 1048576.0),
        );
        gpu(
            &mut o,
            "forge_gpu_utilization_percent",
            "GPU use, 0 to 100.",
            &|g| g.util_percent.map(f64::from),
        );
        gpu(
            &mut o,
            "forge_gpu_temperature_celsius",
            "GPU temperature.",
            &|g| g.temperature_c.map(f64::from),
        );
        gpu(&mut o, "forge_gpu_power_watts", "GPU power draw.", &|g| {
            g.power_w
        });
    }
    Ok((
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        o.0,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_labels_are_written_as_prometheus_reads_them() {
        let mut o = Out::default();
        o.one("forge_x", "gauge", "An x.", 2.5);
        o.family("forge_y", "counter", "A y.");
        o.value(
            "forge_y",
            &[("model", "qwen3:8b"), ("note", "say \"hi\"")],
            3.0,
        );
        assert_eq!(
            o.0,
            "# HELP forge_x An x.\n# TYPE forge_x gauge\nforge_x 2.5\n\
             # HELP forge_y A y.\n# TYPE forge_y counter\nforge_y{model=\"qwen3:8b\",note=\"say \\\"hi\\\"\"} 3\n"
        );
    }
}
