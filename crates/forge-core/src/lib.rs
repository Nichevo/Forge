//! Forge core: the pieces shared by the CLI, the daemon and the desktop app.

pub mod agent;
pub mod anthropic;
pub mod backend;
pub mod browser;
pub mod chat;
pub mod cloud;
pub mod config;
pub mod costs;
pub mod everyday;
pub mod images;
pub mod memory;
pub mod monitor;
pub mod ollama;
pub mod openai;
pub mod permissions;
pub mod planner;
pub mod problems;
pub mod prompts;
pub mod report;
pub mod resources;
pub mod review;
pub mod roles;
pub mod router;
pub mod runner;
pub mod schedule;
pub mod secrets;
pub mod service;
pub mod store;
pub mod tools;
pub mod update;
pub mod walkthrough;
pub mod workspace;

pub use backend::{Backend, BackendConfig, ForgeConfig};
pub use monitor::Monitor;
pub use ollama::OllamaClient;
pub use store::Store;
