//! Forge core: the pieces shared by the CLI, the daemon and the desktop app.

pub mod config;
pub mod monitor;
pub mod ollama;
pub mod runner;
pub mod store;

pub use monitor::Monitor;
pub use ollama::OllamaClient;
pub use store::Store;
