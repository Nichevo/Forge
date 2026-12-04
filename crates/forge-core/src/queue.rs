//! Which queued task starts next.
//!
//! 1. A task marked "do this next" goes first.
//! 2. Then the project's priority: high, normal, low. A task that has waited
//!    a long time moves up a level for every [`AGE_STEP_HOURS`] it waited,
//!    so low-priority work is never left behind for good.
//! 3. Projects at the same level take turns: the one that started a task
//!    longest ago goes first, so one busy project cannot hold the GPUs.
//! 4. Within a project, first come, first served.
//!
//! Forge's own background work (the bench, model trials, scout trials and
//! replays) goes in a low lane behind all of that, however long it has waited,
//! unless you bump it.

use std::cmp::Reverse;
use std::collections::HashMap;

use chrono::{DateTime, Utc};

use crate::store::Task;

/// Hours of waiting that lift a task one priority level.
pub const AGE_STEP_HOURS: i64 = 2;

/// A priority level in words, for the window and the CLI.
pub fn priority_name(p: i64) -> &'static str {
    match p {
        p if p > 0 => "high",
        p if p < 0 => "low",
        _ => "normal",
    }
}

/// "high", "normal" or "low" to a level.
pub fn parse_priority(s: &str) -> Option<i64> {
    match s.trim().to_ascii_lowercase().as_str() {
        "high" | "1" => Some(1),
        "normal" | "0" | "" => Some(0),
        "low" | "-1" => Some(-1),
        _ => None,
    }
}

/// The level a task counts at now: its project's priority, plus one for
/// each [`AGE_STEP_HOURS`] it has waited, at most two levels above high.
pub fn effective_priority(
    project_priority: i64,
    waiting_since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> i64 {
    let waited = (now - waiting_since).num_hours().max(0);
    (project_priority + waited / AGE_STEP_HOURS).min(3)
}

/// Forge's own background work: the bench, new-model and scout trials,
/// replays from the look back and bake-offs. It waits behind your tasks.
pub fn background(t: &Task) -> bool {
    if t.project == crate::bench::PROJECT {
        return true;
    }
    let title = t.title.trim_start().to_ascii_lowercase();
    ["[bench]", "[trial]", "[replay]", "[bake-off]", "[scout]"]
        .iter()
        .any(|p| title.starts_with(p))
}

/// Put queued tasks in the order they should start.
pub fn order(
    mut tasks: Vec<Task>,
    priority: &HashMap<String, i64>,
    last_start: &HashMap<String, DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Vec<Task> {
    tasks.sort_by_key(|t| {
        let p = priority.get(&t.project).copied().unwrap_or(0);
        (
            Reverse(t.bump),
            // Background work last, unless you bumped it.
            !t.bump && background(t),
            Reverse(effective_priority(p, t.updated_at, now)),
            // Never started counts as longest ago.
            last_start
                .get(&t.project)
                .copied()
                .unwrap_or(DateTime::<Utc>::MIN_UTC),
            t.updated_at,
            t.id,
        )
    });
    tasks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewTask, Store};
    use chrono::Duration;

    fn tasks(spec: &[(&str, i64)]) -> Vec<Task> {
        let store = Store::open_in_memory().unwrap();
        spec.iter()
            .map(|(project, minutes_ago)| {
                let mut t = store
                    .add_task(&NewTask {
                        project: project.to_string(),
                        title: "t".into(),
                        queued: true,
                        ..Default::default()
                    })
                    .unwrap();
                t.updated_at = Utc::now() - Duration::minutes(*minutes_ago);
                t
            })
            .collect()
    }

    fn projects(list: &[Task]) -> Vec<String> {
        list.iter().map(|t| t.project.clone()).collect()
    }

    #[test]
    fn high_priority_goes_first_and_bump_beats_it() {
        let mut list = tasks(&[("low", 30), ("normal", 20), ("high", 10)]);
        let prio = HashMap::from([("low".to_string(), -1), ("high".to_string(), 1)]);
        let now = Utc::now();
        assert_eq!(
            projects(&order(list.clone(), &prio, &HashMap::new(), now)),
            ["high", "normal", "low"]
        );
        list[0].bump = true;
        assert_eq!(order(list, &prio, &HashMap::new(), now)[0].project, "low");
    }

    #[test]
    fn background_work_waits_behind_yours_however_old() {
        let mut list = tasks(&[("bench", 600), ("low", 1), ("home", 300)]);
        list[2].title = "[trial] Sum a list".into();
        let prio = HashMap::from([("low".to_string(), -1)]);
        let now = Utc::now();
        let order1 = order(list.clone(), &prio, &HashMap::new(), now);
        assert_eq!(projects(&order1), ["low", "bench", "home"]);
        list[0].bump = true;
        assert_eq!(order(list, &prio, &HashMap::new(), now)[0].project, "bench");
    }

    #[test]
    fn projects_at_the_same_level_take_turns() {
        // "a" has three queued and started a task a minute ago; "b" waits.
        let list = tasks(&[("a", 30), ("a", 29), ("a", 28), ("b", 5)]);
        let now = Utc::now();
        let last = HashMap::from([("a".to_string(), now - Duration::minutes(1))]);
        assert_eq!(order(list, &HashMap::new(), &last, now)[0].project, "b");
    }

    #[test]
    fn low_priority_work_moves_up_as_it_waits() {
        let list = tasks(&[("normal", 1), ("low", 60 * 5)]);
        let prio = HashMap::from([("low".to_string(), -1)]);
        // Five hours waiting lifts low two levels, past normal.
        assert_eq!(
            order(list, &prio, &HashMap::new(), Utc::now())[0].project,
            "low"
        );
        assert_eq!(parse_priority("High"), Some(1));
        assert_eq!(priority_name(-1), "low");
    }
}
