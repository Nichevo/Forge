//! Forge core: the pieces shared by the CLI, the daemon and the desktop app.

pub mod backend;
pub mod chat;
pub mod config;
pub mod monitor;
pub mod ollama;
pub mod openai;
pub mod runner;
pub mod store;

pub use backend::{Backend, BackendConfig, ForgeConfig};
pub use monitor::Monitor;
pub use ollama::OllamaClient;
pub use store::Store;
