//! What the quick window shows and what a click or key does to it, apart
//! from drawing it.

use std::collections::HashMap;

use forge_core::drives_now::Drive;
use forge_core::programs::usual::{Graph, Mark};
use serde_json::Value;

use super::{end, App, Proc, VecDeque};

/// Points kept for the graphs on top, one a second.
const KEPT: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Name,
    Cpu,
    Ram,
    Disk,
    Gpu,
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Nothing,
    Sort(Column),
    Row(usize),
    End(usize),
    Yes {
        tree: bool,
    },
    Force,
    No,
    /// Open the full page in Forge.
    Forge,
}

/// The whole PC now: CPU 0 to 100, RAM in MB.
#[derive(Debug, Clone, Copy, Default)]
pub struct Whole {
    pub cpu: f32,
    pub ram: u64,
    pub total: u64,
}

/// What the background service adds about a program.
#[derive(Debug, Clone, Default)]
pub struct Known {
    pub marks: Vec<Mark>,
    pub graph: Graph,
    pub gpu: Option<f32>,
    pub vram: Option<u64>,
    /// The high end of its usual CPU use.
    pub usual_cpu: Option<f64>,
}

/// The service's last answer.
#[derive(Debug, Clone, Default)]
pub struct Service {
    pub apps: HashMap<String, Known>,
    /// The graphics card: busy 0 to 100, VRAM used and there is, in MB.
    pub gpu: Option<(f32, u64, u64)>,
    /// The last ten minutes of each, so what happened before the window was
    /// opened shows too.
    pub cpu_line: Vec<f32>,
    pub ram_line: Vec<f32>,
    pub gpu_line: Vec<f32>,
    pub vram_line: Vec<f32>,
}

impl Service {
    pub fn read(list: &Value, pc: Option<&Value>) -> Self {
        let part = |v: &Value| serde_json::from_value(v.clone()).ok();
        let apps = list["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let known = Known {
                    marks: serde_json::from_value(a["marks"].clone()).unwrap_or_default(),
                    graph: serde_json::from_value(a["graph"].clone()).unwrap_or_default(),
                    gpu: part(&a["gpu_percent"]),
                    vram: a["vram_mb"].as_u64(),
                    usual_cpu: a["usual"]["high"]["cpu"].as_f64(),
                };
                Some((a["key"].as_str()?.to_string(), known))
            })
            .collect();
        let Some(pc) = pc else {
            return Self {
                apps,
                ..Self::default()
            };
        };
        // The card with the most memory, as Live use shows it.
        let gpu = pc["now"]["gpus"]
            .as_array()
            .into_iter()
            .flatten()
            .max_by_key(|g| g["vram_total_mb"].as_u64())
            .map(|g| {
                (
                    g["util_percent"].as_f64().unwrap_or(0.0) as f32,
                    g["vram_used_mb"].as_u64().unwrap_or(0),
                    g["vram_total_mb"].as_u64().unwrap_or(0),
                )
            });
        let line = |k: &str| {
            pc["history"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p[k].as_f64().map(|v| v as f32))
                .collect()
        };
        Self {
            apps,
            gpu,
            cpu_line: line("cpu"),
            ram_line: line("ram_used_mb"),
            gpu_line: line("gpu_util"),
            vram_line: line("vram_used_mb"),
        }
    }
}

/// Ending a program: asked about, or told that it is still open.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ask {
    pub key: String,
    pub name: String,
    pub tree: bool,
    /// It was asked to close and is still open: the next press forces it.
    pub force: bool,
    pub words: String,
}

/// Where something was drawn, for clicks: left, top, right, bottom.
pub type Spot = (i32, i32, i32, i32);

pub struct Model {
    pub dark: bool,
    pub apps: Vec<App>,
    procs: Vec<Proc>,
    pub whole: Whole,
    pub cpu: VecDeque<f32>,
    pub ram: VecDeque<f32>,
    pub drives: Vec<Drive>,
    pub service: Option<Service>,
    pub sort: Column,
    pub up: bool,
    pub search: String,
    /// The program picked, by its key, so it stays picked as rows move.
    pub picked: Option<String>,
    /// Keys in the order shown.
    pub order: Vec<String>,
    pub first: usize,
    /// Rows that fit, set when drawn.
    pub fits: usize,
    pub ask: Option<Ask>,
    /// How the last End went.
    pub said: String,
    pub pointer: Option<(i32, i32)>,
    /// Set while drawing: what can be pressed, and the list's place.
    pub spots: Vec<(Spot, Hit)>,
    pub list: Spot,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            dark: false,
            apps: Vec::new(),
            procs: Vec::new(),
            whole: Whole::default(),
            cpu: VecDeque::new(),
            ram: VecDeque::new(),
            drives: Vec::new(),
            service: None,
            sort: Column::Cpu,
            up: false,
            search: String::new(),
            picked: None,
            order: Vec::new(),
            first: 0,
            fits: 10,
            ask: None,
            said: String::new(),
            pointer: None,
            spots: Vec::new(),
            list: (0, 0, 0, 0),
        }
    }
}

fn inside(s: Spot, x: i32, y: i32) -> bool {
    x >= s.0 && x < s.2 && y >= s.1 && y < s.3
}

pub fn title(a: &App) -> &str {
    a.title.as_deref().unwrap_or(&a.name)
}

impl Model {
    /// The window was opened: start clean, sorted as last time.
    pub fn opened(&mut self) {
        self.search.clear();
        self.ask = None;
        self.said.clear();
        self.picked = None;
        self.first = 0;
        self.pointer = None;
        self.cpu.clear();
        self.ram.clear();
        self.arrange(false);
    }

    /// Take in a fresh list. `first`: the quick look at opening, which has
    /// no CPU or disk use yet, so the ones shown before are kept.
    pub fn take(&mut self, mut apps: Vec<App>, procs: Vec<Proc>, whole: Whole, first: bool) {
        if first {
            for a in &mut apps {
                if let Some(old) = self.apps.iter().find(|o| o.key == a.key) {
                    a.cpu_percent = old.cpu_percent;
                    a.disk_kb_s = old.disk_kb_s;
                }
            }
        } else {
            for (line, v) in [
                (&mut self.cpu, whole.cpu),
                (&mut self.ram, whole.ram as f32),
            ] {
                line.push_back(v);
                while line.len() > KEPT {
                    line.pop_front();
                }
            }
        }
        self.apps = apps;
        self.procs = procs;
        self.whole = whole;
        self.again();
    }

    /// New numbers came. Rows hold still while the pointer is over them or
    /// a question is open, so the one pressed is the one meant.
    pub fn again(&mut self) {
        let hold = self.ask.is_some() || self.pointer.is_some_and(|(x, y)| inside(self.list, x, y));
        self.arrange(hold);
    }

    pub fn known(&self, key: &str) -> Option<&Known> {
        self.service.as_ref()?.apps.get(key)
    }

    fn value(&self, a: &App, c: Column) -> f64 {
        match c {
            Column::Name => 0.0,
            Column::Cpu => f64::from(a.cpu_percent),
            Column::Ram => a.ram_mb as f64,
            Column::Disk => a.disk_kb_s,
            Column::Gpu => f64::from(self.known(&a.key).and_then(|k| k.gpu).unwrap_or(0.0)),
        }
    }

    fn arrange(&mut self, hold: bool) {
        let q = self.search.trim().to_lowercase();
        let mut list: Vec<&App> = self
            .apps
            .iter()
            .filter(|a| {
                q.is_empty()
                    || a.name.to_lowercase().contains(&q)
                    || title(a).to_lowercase().contains(&q)
            })
            .collect();
        if self.sort == Column::Name {
            list.sort_by_key(|a| title(a).to_lowercase());
        } else {
            list.sort_by(|a, b| {
                self.value(b, self.sort)
                    .total_cmp(&self.value(a, self.sort))
                    .then(b.ram_mb.cmp(&a.ram_mb))
            });
        }
        if self.up {
            list.reverse();
        }
        if hold {
            let at: HashMap<&str, usize> = self
                .order
                .iter()
                .enumerate()
                .map(|(i, k)| (k.as_str(), i))
                .collect();
            list.sort_by_key(|a| at.get(a.key.as_str()).copied().unwrap_or(usize::MAX));
        }
        self.order = list.iter().map(|a| a.key.clone()).collect();
        self.first = self.first.min(self.order.len().saturating_sub(self.fits));
    }

    /// The programs in the order shown.
    pub fn rows(&self) -> Vec<&App> {
        let by: HashMap<&str, &App> = self.apps.iter().map(|a| (a.key.as_str(), a)).collect();
        self.order
            .iter()
            .filter_map(|k| by.get(k.as_str()).copied())
            .collect()
    }

    /// What stands out now, worst first: (name, mark).
    pub fn stands_out(&self) -> Vec<(&App, &Mark)> {
        let mut out: Vec<(&App, &Mark)> = self
            .apps
            .iter()
            .filter_map(|a| self.known(&a.key).map(|k| (a, k)))
            .flat_map(|(a, k)| k.marks.iter().map(move |m| (a, m)))
            .filter(|(_, m)| m.kind != "new")
            .collect();
        out.sort_by_key(|(_, m)| {
            ["not_responding", "unusual", "leak"]
                .iter()
                .position(|k| *k == m.kind)
        });
        out
    }

    pub fn hit(&self, x: i32, y: i32) -> Hit {
        self.spots
            .iter()
            .rev()
            .find(|(s, _)| inside(*s, x, y))
            .map_or(Hit::Nothing, |(_, h)| *h)
    }

    /// The pointer moved: whether what it is over changed.
    pub fn point_at(&mut self, at: Option<(i32, i32)>) -> bool {
        let over = |p: Option<(i32, i32)>| p.map(|(x, y)| self.hit(x, y));
        let changed = over(self.pointer) != over(at);
        self.pointer = at;
        changed
    }

    pub fn sort_by(&mut self, c: Column) {
        if self.sort == c {
            self.up = !self.up;
        } else {
            self.sort = c;
            self.up = false;
        }
        self.first = 0;
        self.arrange(false);
    }

    pub fn pick(&mut self, row: usize) {
        let key = self.order.get(row).cloned();
        if self
            .ask
            .as_ref()
            .is_some_and(|a| Some(&a.key) != key.as_ref())
        {
            self.ask = None;
        }
        self.picked = key;
    }

    /// Move the pick up or down, scrolling to it.
    pub fn step(&mut self, by: i32) -> Hit {
        if self.order.is_empty() {
            return Hit::Nothing;
        }
        let last = self.order.len() - 1;
        let at = self
            .picked
            .as_ref()
            .and_then(|k| self.order.iter().position(|o| o == k));
        let to = match at {
            Some(i) => i.saturating_add_signed(by as isize).min(last),
            None => self.first.min(last),
        };
        if to < self.first {
            self.first = to;
        } else if to >= self.first + self.fits {
            self.first = to + 1 - self.fits;
        }
        Hit::Row(to)
    }

    pub fn scroll(&mut self, rows: i32) {
        self.first = self
            .first
            .saturating_add_signed(rows as isize)
            .min(self.order.len().saturating_sub(self.fits));
    }

    pub fn ask_end(&mut self) {
        let Some(a) = self
            .picked
            .as_ref()
            .and_then(|k| self.apps.iter().find(|a| a.key == *k))
        else {
            return;
        };
        if let Some(why) = &a.keep {
            self.said = format!("Forge won't end {}. {why}", title(a));
            return;
        }
        self.said.clear();
        self.ask = Some(Ask {
            key: a.key.clone(),
            name: title(a).to_string(),
            words: format!("End {}?", title(a)),
            ..Ask::default()
        });
    }

    pub fn confirm(&mut self, tree: bool) -> Option<(Ask, Vec<Proc>)> {
        let mut ask = self.ask.take()?;
        ask.tree = tree;
        self.said = format!("Asking {} to close…", ask.name);
        Some((ask, self.procs.clone()))
    }

    pub fn confirm_force(&mut self) -> Option<(Ask, Vec<Proc>)> {
        let ask = self.ask.take()?;
        self.said = format!("Ending {}…", ask.name);
        Some((ask, self.procs.clone()))
    }

    pub fn ended(&mut self, ask: Ask, done: Result<end::Ended, String>) {
        match done {
            Ok(d) if d.asked && !d.gone => {
                self.said.clear();
                self.ask = Some(Ask {
                    force: true,
                    words: format!("{} is still open. It may be asking you to save.", ask.name),
                    ..ask
                });
            }
            Ok(d) => self.said = d.words,
            Err(e) => self.said = e,
        }
    }

    /// Esc: take back the question, then the search. False when there is
    /// nothing left to take back, and the window should close.
    pub fn back(&mut self) -> bool {
        if self.ask.take().is_some() {
            return true;
        }
        if self.search.is_empty() {
            return false;
        }
        self.search.clear();
        self.arrange(false);
        true
    }

    /// A letter typed goes into the search.
    pub fn typed(&mut self, c: char) -> bool {
        match c {
            '\u{8}' => {
                self.search.pop();
            }
            c if !c.is_control() && self.search.chars().count() < 40 => self.search.push(c),
            _ => return false,
        }
        self.ask = None;
        self.first = 0;
        self.arrange(false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn app(key: &str, cpu: f32, ram_mb: u64) -> App {
        App {
            key: key.into(),
            name: key.into(),
            processes: 1,
            cpu_percent: cpu,
            ram_mb,
            ..App::default()
        }
    }

    fn model() -> Model {
        let mut m = Model::default();
        m.take(
            vec![
                app("firefox", 30.0, 4000),
                app("code", 2.0, 6000),
                app("node", 5.0, 100),
            ],
            Vec::new(),
            Whole::default(),
            false,
        );
        m
    }

    #[test]
    fn rows_sort_filter_and_hold_still_under_the_pointer() {
        let mut m = model();
        assert_eq!(m.order, ["firefox", "node", "code"]);
        m.sort_by(Column::Ram);
        assert_eq!(m.order, ["code", "firefox", "node"]);
        m.list = (0, 0, 100, 100);
        m.pointer = Some((5, 5));
        m.take(
            vec![
                app("new", 0.0, 9000),
                app("node", 0.0, 8000),
                app("code", 0.0, 1),
            ],
            Vec::new(),
            Whole::default(),
            false,
        );
        assert_eq!(m.order, ["code", "node", "new"]);
        m.pointer = None;
        m.again();
        assert_eq!(m.order, ["new", "node", "code"]);
        for c in "OD".chars() {
            assert!(m.typed(c));
        }
        assert_eq!(m.order, ["node", "code"]);
        // Esc clears the search first, then closes.
        assert!(m.back());
        assert!(!m.back());
    }

    #[test]
    fn end_asks_then_offers_force_only_when_it_stays_open() {
        let mut m = model();
        m.ask_end();
        assert!(m.ask.is_none(), "nothing is picked yet");
        m.pick(0);
        m.ask_end();
        assert_eq!(m.ask.as_ref().unwrap().words, "End firefox?");
        let (ask, _) = m.confirm(true).unwrap();
        assert!(ask.tree && !ask.force);
        m.ended(
            ask,
            Ok(end::Ended {
                asked: true,
                left: 1,
                ..end::Ended::default()
            }),
        );
        let (ask, _) = m.confirm_force().unwrap();
        assert!(ask.force && ask.tree);
        m.ended(ask, Err("Windows said no.".into()));
        assert_eq!(m.said, "Windows said no.");
        // What Forge keeps is never asked about.
        m.apps[0].keep = Some("Windows needs it.".into());
        m.pick(0);
        m.ask_end();
        assert!(m.ask.is_none());
        assert!(m.said.contains("Windows needs it."));
    }

    #[test]
    fn the_keys_move_the_pick_and_scroll_to_it() {
        let mut m = model();
        m.fits = 2;
        assert_eq!(m.step(1), Hit::Row(0));
        m.pick(0);
        assert_eq!(m.step(10), Hit::Row(2));
        assert_eq!(m.first, 1);
        m.scroll(-9);
        assert_eq!(m.first, 0);
        m.scroll(9);
        assert_eq!(m.first, 1);
    }

    #[test]
    fn the_services_answer_is_read_and_a_bad_one_does_no_harm() {
        let list = json!({"apps": [{"key": "firefox", "gpu_percent": 12.5, "vram_mb": 900,
            "marks": [{"kind": "unusual", "short": "CPU high", "words": "Using 30%."}],
            "graph": {"cpu": [1.0], "ram_mb": [2.0], "disk_kb_s": [0.0], "gpu": [0.0]},
            "usual": {"high": {"cpu": 5.0}}}]});
        let pc = json!({"now": {"gpus": [{"vram_total_mb": 32000, "vram_used_mb": 9000, "util_percent": 40}]},
            "history": [{"gpu_util": 10}, {"gpu_util": null}, {"gpu_util": 40}]});
        let s = Service::read(&list, Some(&pc));
        assert_eq!(s.gpu, Some((40.0, 9000, 32000)));
        assert_eq!(s.gpu_line, [10.0, 40.0]);
        assert_eq!(s.apps["firefox"].usual_cpu, Some(5.0));
        let mut m = model();
        m.service = Some(s);
        assert_eq!(m.stands_out()[0].1.short, "CPU high");
        assert!(Service::read(&json!({"error": "no"}), None).apps.is_empty());
    }
}
