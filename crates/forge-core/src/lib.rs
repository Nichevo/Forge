//! Forge core: the pieces shared by the CLI, the daemon and the desktop app.

pub mod agent;
pub mod ai_use;
pub mod allow;
pub mod anthropic;
pub mod aside;
pub mod backend;
pub mod background;
pub mod backup;
pub mod bench;
pub mod brief;
pub mod bringback;
pub mod browser;
pub mod bughunt;
pub mod carry_on;
pub mod chat;
pub mod checks;
pub mod citations;
pub mod clarify;
pub mod clips;
pub mod cloud;
pub mod code_notes;
pub mod commands;
pub mod conda;
pub mod config;
pub mod connect;
pub mod connections;
pub mod containercheck;
pub mod containers;
pub mod containment;
pub mod costs;
pub mod docs;
pub mod docs_meaning;
pub mod drives_now;
pub mod editor;
pub mod epic_budget;
pub mod epics;
pub mod eta;
pub mod events;
pub mod everyday;
pub mod explain;
pub mod fact_keeper;
pub mod feedback;
pub mod findings;
pub mod forgeignore;
pub mod freehand;
pub mod gpu_counters;
pub mod grading;
pub mod guardrails;
pub mod handoff;
pub mod health;
pub mod helpers;
pub mod history;
pub mod holdout;
pub mod house_rules;
pub mod images;
pub mod judge;
pub mod keep;
pub mod lean;
pub mod lineup;
pub mod live;
pub mod logline;
pub mod lookback;
pub mod marks;
pub mod mcp_client;
pub mod memory;
pub mod memory_server;
pub mod memory_sync;
pub mod minds;
pub mod mockups;
pub mod modelcards;
pub mod models;
pub mod moments;
pub mod monitor;
pub mod newest_pictures;
pub mod next_ask;
pub mod noticed;
pub mod ocr;
pub mod oldchats;
pub mod ollama;
pub mod ollama_card;
pub mod openai;
pub mod outside;
pub mod pagecheck;
pub mod pair;
pub mod pair_stats;
pub mod pair_sub;
pub mod pccare;
pub mod permissions;
pub mod planner;
pub mod pr_checks;
pub mod preview;
pub mod problems;
pub mod programs;
pub mod project_notes;
pub mod prompts;
pub mod pyscan;
pub mod question;
pub mod queue;
pub mod quiet;
pub mod race;
pub mod readback;
pub mod reading;
pub mod recall;
pub mod repomap;
pub mod report;
pub mod reports;
pub mod reputation;
pub mod resources;
pub mod review;
pub mod roles;
pub mod router;
pub mod rules;
pub mod runbooks;
pub mod runner;
pub mod sandbox;
pub mod schedule;
pub mod schedule_plan;
pub mod scout;
pub mod screen;
pub mod secrets;
pub mod selfview;
pub mod service;
pub mod sessions;
pub mod shown;
pub mod slowdown;
pub mod snapshot;
pub mod space;
pub mod specialist;
pub mod startup;
pub mod stepnotes;
pub mod steps;
pub mod store;
pub mod tasks_md;
pub mod think;
pub mod toolkit;
pub mod tools;
pub mod transcribe;
pub mod tuning;
pub mod update;
pub mod usage;
pub mod variety;
pub mod verdict;
pub mod vocab;
pub mod waiting;
pub mod walkthrough;
pub mod web_searches;
pub mod window_crash;
pub mod winlog;
pub mod workspace;

pub use backend::{Backend, BackendConfig, ForgeConfig};
pub use monitor::Monitor;
pub use ollama::OllamaClient;
pub use store::Store;

/// Lock a mutex even if a thread panicked while holding it. The data a
/// Forge mutex guards (caches, live status, open handles) stays usable
/// after such a panic, and one failed request must not take every later
/// request down with it, as `lock().unwrap()` would.
pub trait Locked<T> {
    fn locked(&self) -> std::sync::MutexGuard<'_, T>;
}

impl<T> Locked<T> for std::sync::Mutex<T> {
    fn locked(&self) -> std::sync::MutexGuard<'_, T> {
        self.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod locked_tests {
    use super::Locked;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_poisoned_lock_still_opens() {
        let m = Arc::new(Mutex::new(1));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let _g = m2.locked();
            panic!("a request failed while holding the lock");
        })
        .join();
        assert!(m.is_poisoned());
        *m.locked() += 1;
        assert_eq!(*m.locked(), 2);
    }
}
