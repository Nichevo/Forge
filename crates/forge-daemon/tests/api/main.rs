//! The service's HTTP API, tested end to end against a fake Ollama. One
//! test binary on purpose: separate files would each link the whole service.

use forge_core::store::{TaskStatus, TaskTemplate};
use forge_core::ForgeConfig;
use forge_daemon::{app, prepare, read_local_token, spawn_workers, Paths, Shared};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

mod helpers;
use helpers::*;

mod access;
mod epics;
mod knowledge;
mod models;
mod questions;
mod schedules;
mod service;
mod speed;
mod tasks;
