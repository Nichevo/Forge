//! The Forge background service (`forged`, or `forge serve`).
//!
//! It runs queued tasks on the right backend when there is room (free VRAM
//! for local GPUs, a slot limit for every backend), fires schedules and
//! catches up the ones missed while the PC slept, holds approvals until
//! someone answers, and serves a small JSON API for the CLI and for paired
//! devices on your tailnet.
//!
//! It listens only on this PC (127.0.0.1) or a Tailscale address. Every API
//! call needs a device token: the CLI on this PC reads its token from the
//! data folder; phones and laptops are paired once with `forge devices pair`.

mod agent;
mod api;
mod auth;
pub mod desktop;
mod gui_api;
mod ui;
mod worker;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use forge_core::runner::{Answer, Env};
use forge_core::secrets::Secrets;
use forge_core::{ForgeConfig, Store};
use serde::Serialize;
use tokio::sync::{oneshot, Notify};

pub use agent::{agent_router, new_agent_token, serve_agent};
pub use auth::{hash_token, new_token, read_local_token, LOCAL_TOKEN_FILE};

/// Fire due schedules once (the scheduler does this every 30 seconds).
pub async fn fire_due_schedules(shared: &Arc<Shared>) -> Result<Vec<i64>> {
    worker::fire_due(shared).await
}

/// Where the service finds its files.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub db: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            config: forge_core::config::config_path()?,
            db: forge_core::config::db_path()?,
            data_dir: forge_core::config::data_dir()?,
        })
    }
}

/// A task that is running now.
#[derive(Debug, Clone, Serialize)]
pub struct RunningTask {
    pub task_id: i64,
    pub title: String,
    pub backend: String,
    pub model: String,
    pub started_at: DateTime<Utc>,
    /// The last part of what the model has written, for the live view.
    pub live: String,
}

/// A schedule that fired late because the PC was off or asleep.
#[derive(Debug, Clone, Serialize)]
pub struct Missed {
    pub schedule: String,
    pub missed: usize,
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
    pub caught_up_as_task: i64,
}

/// State shared by the API and the workers.
pub struct Shared {
    pub paths: Paths,
    pub env: Env,
    pub(crate) approvals: Mutex<HashMap<i64, oneshot::Sender<Answer>>>,
    pub(crate) running: Mutex<HashMap<i64, (RunningTask, tokio::task::AbortHandle)>>,
    pub(crate) missed: Mutex<Vec<Missed>>,
    pub(crate) wake: Notify,
    /// Set by `POST /api/shutdown` (used by `forge update`).
    pub(crate) shutdown: Notify,
    /// A newer release, if the daily check found one.
    pub(crate) update: Mutex<Option<AvailableUpdate>>,
    http: reqwest::Client,
}

/// A newer version of Forge that has been published.
#[derive(Debug, Clone, Serialize)]
pub struct AvailableUpdate {
    pub version: String,
    pub page: String,
    pub notes: String,
}

impl Shared {
    pub fn new(paths: Paths, config: ForgeConfig) -> Self {
        let secrets = Arc::new(Secrets::new(config.secrets.clone()));
        Self {
            env: Env {
                config,
                secrets,
                data_dir: paths.data_dir.clone(),
            },
            paths,
            approvals: Mutex::new(HashMap::new()),
            running: Mutex::new(HashMap::new()),
            missed: Mutex::new(Vec::new()),
            wake: Notify::new(),
            shutdown: Notify::new(),
            update: Mutex::new(None),
            http: reqwest::Client::new(),
        }
    }

    pub fn store(&self) -> Result<Store> {
        Store::open(&self.paths.db)
    }

    /// Send a phone notification through ntfy, if configured. Failures are
    /// ignored: a notification is a convenience, not part of the work.
    pub(crate) async fn notify(&self, title: &str, body: &str, tags: &str) {
        let Some(url) = self.env.config.daemon.ntfy_url.as_deref() else {
            return;
        };
        let body = self.env.secrets.redact(body);
        let _ = self
            .http
            .post(url)
            .header("Title", title)
            .header("Tags", tags)
            .body(body)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await;
    }
}

/// Wait until someone asks the service to stop through the API.
pub async fn wait_for_shutdown(shared: &Shared) {
    shared.shutdown.notified().await
}

/// Only this PC or a Tailscale address may be listened on.
pub fn check_listen_address(addr: &str) -> Result<SocketAddr> {
    let sa: SocketAddr = addr
        .parse()
        .with_context(|| format!("'{addr}' is not an address like 127.0.0.1:7171"))?;
    let ok = match sa.ip() {
        IpAddr::V4(ip) => {
            let o = ip.octets();
            ip.is_loopback() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            ip.is_loopback() || (s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0)
        }
    };
    if !ok {
        bail!(
            "Forge only listens on this PC (127.0.0.1) or a Tailscale address (100.x.y.z), not {}. \
             To reach Forge from your other devices, keep 127.0.0.1 and run `tailscale serve 7171`",
            sa.ip()
        );
    }
    Ok(sa)
}

/// The HTTP API.
pub fn app(shared: Arc<Shared>) -> axum::Router {
    api::router(shared)
}

/// Start the queue worker and the scheduler.
pub fn spawn_workers(shared: Arc<Shared>) -> Vec<tokio::task::JoinHandle<()>> {
    vec![
        tokio::spawn(worker::run_queue(shared.clone())),
        tokio::spawn(worker::run_schedules(shared.clone())),
        tokio::spawn(worker::check_updates(shared)),
    ]
}

/// Prepare the database after a crash or restart and write this PC's
/// token for the CLI.
pub fn prepare(shared: &Shared) -> Result<()> {
    let store = shared.store()?;
    for run in store.list_runs(None)? {
        if run.status == forge_core::store::RunStatus::Running {
            store.expire_approvals(Some(run.id))?;
        }
    }
    store.cancel_stale_runs()?;
    for t in store.tasks_with_status(forge_core::store::TaskStatus::Running)? {
        store.add_note(
            t.id,
            "forge",
            "message",
            "Forge restarted while this task was running; it will run again.",
        )?;
        store.set_task_status(t.id, forge_core::store::TaskStatus::Queued)?;
    }
    auth::write_local_token(&store, &shared.paths.data_dir)
}

/// Run the service until Ctrl+C.
pub async fn serve(paths: Paths) -> Result<()> {
    let config = ForgeConfig::load(&paths.config)?;
    let addr = check_listen_address(&config.daemon.listen)?;
    std::fs::create_dir_all(&paths.data_dir)?;
    if let Ok(dir) = forge_core::update::install_dir() {
        forge_core::update::remove_leftovers(&dir);
    }
    let shared = Arc::new(Shared::new(paths, config));

    prepare(&shared)?;

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("listening on {addr}; is Forge already running?"))?;
    println!(
        "Forge {} is running on http://{addr}",
        forge_core::update::CURRENT_VERSION
    );
    println!("  config: {}", shared.paths.config.display());
    println!("  data:   {}", shared.paths.data_dir.display());
    println!("Press Ctrl+C to stop.");

    let workers = spawn_workers(shared.clone());
    let app = api::router(shared.clone());
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown({
        let shared = shared.clone();
        async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = wait_for_shutdown(&shared) => {}
            }
        }
    })
    .await?;
    for w in workers {
        w.abort();
    }
    let running: Vec<i64> = shared.running.lock().unwrap().keys().copied().collect();
    for id in running {
        worker::stop_task(&shared, id, "Forge was stopped")?;
    }
    println!("Forge stopped.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_and_tailscale_addresses_are_allowed() {
        assert!(check_listen_address("127.0.0.1:7171").is_ok());
        assert!(check_listen_address("100.101.102.103:7171").is_ok());
        assert!(check_listen_address("[::1]:7171").is_ok());
        assert!(check_listen_address("0.0.0.0:7171").is_err());
        assert!(check_listen_address("192.168.1.10:7171").is_err());
        assert!(check_listen_address("100.200.1.1:7171").is_err());
        assert!(check_listen_address("localhost").is_err());
    }
}
