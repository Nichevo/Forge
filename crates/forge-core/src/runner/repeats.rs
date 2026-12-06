//! A loop guard: a model that makes the very same tool call and gets the
//! very same result again and again is stuck. On the third time it is
//! told so; on the fifth the run is handed back instead of burning time.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use serde_json::Value;

/// The time the same call with the same result gets a nudge.
pub(super) const NUDGE_AT: usize = 3;
/// The time the run stops and is handed back.
pub(super) const STOP_AT: usize = 5;

pub(super) const NUDGE: &str = "[Forge] This is the third time you made this exact call and got the \
same result. Doing it again will not change anything. Try something different, or call hand_back and \
say what is stuck.";

#[derive(Default)]
pub(super) struct Repeats {
    /// For each call (name and arguments): its last result, and how many
    /// times in a row it came back the same.
    seen: HashMap<u64, (u64, usize)>,
}

fn hash<T: Hash + ?Sized>(t: &T) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

impl Repeats {
    /// Note a call and its result; how many times in a row this call has
    /// given this result.
    pub(super) fn note(&mut self, name: &str, args: &Value, result: &str) -> usize {
        // serde_json keeps object keys sorted, so the same arguments in
        // another order are the same call.
        let key = hash(&format!("{name}\u{0}{args}"));
        let got = hash(result);
        let e = self.seen.entry(key).or_insert((got, 0));
        if e.0 == got {
            e.1 += 1;
        } else {
            *e = (got, 1);
        }
        e.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_same_call_and_result_counts_up() {
        let mut r = Repeats::default();
        let a = json!({"path": "x.txt"});
        assert_eq!(r.note("read_file", &a, "nope"), 1);
        assert_eq!(r.note("read_file", &a, "nope"), 2);
        assert_eq!(r.note("list_dir", &json!({}), "a"), 1, "other calls apart");
        assert_eq!(r.note("read_file", &a, "nope"), NUDGE_AT);
        // A different result (the file changed) starts again.
        assert_eq!(r.note("read_file", &a, "now there"), 1);
        assert_eq!(
            r.note("read_file", &json!({"path": "y.txt"}), "nope"),
            1,
            "other arguments apart"
        );
    }
}
