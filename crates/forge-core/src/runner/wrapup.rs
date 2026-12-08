//! Running out of model turns. A few turns before the last, the model is
//! told how many are left and to start writing up. At the last, rather
//! than fail with nothing to show, it gets one more turn without tools to
//! write its answer from what it has; that answer is kept on the run (the
//! run still counts as not finished, so checks and scores know).

use crate::backend::Backend;
use crate::chat::{ChatMessage, ChatOptions, ChatResult};

/// Turns before the last at which the model is told to write up.
pub const WARN_TURNS: usize = 5;

/// The warning, once, when `left` turns remain of `max`.
pub fn warning(left: usize, max: usize) -> String {
    format!(
        "[Forge: you have {left} model turns left of {max}. Stop gathering now: at most one or two more \
         tool calls, then write your answer from what you have, and say plainly what you could not check.]"
    )
}

/// Whether to warn before turn `steps + 1` of `max`.
pub fn should_warn(steps: usize, max: usize) -> bool {
    max > WARN_TURNS * 2 && steps + WARN_TURNS == max
}

/// The last ask, with tools taken away.
pub const WRITE_UP: &str = "[Forge: you have used all your model turns, and there are no more tool calls. \
Write your answer now from what you have found so far, as complete as you can make it. Mark anything you \
did not get to check, and keep the sources you used. If the task asks for an \"NN%\" line or other set \
ending, still end with it.]";

/// Why the run stopped, for the person: what happened and what to do.
pub fn stopped(max: usize, kept: bool) -> String {
    if kept {
        format!(
            "stopped after {max} model turns without finishing; it was asked to write up what it had, and \
             that is kept as its answer. Try again to give it a fresh start, or ask for less at once."
        )
    } else {
        format!(
            "stopped after {max} model turns without finishing, and wrote nothing up. Try again, try \
             another model, or ask for less at once."
        )
    }
}

/// One last turn without tools. The reply, if it said anything.
pub async fn write_up(
    backend: &Backend,
    model: &str,
    messages: &[ChatMessage],
    opts: &ChatOptions,
) -> Option<(ChatMessage, ChatResult)> {
    let mut ask = messages.to_vec();
    let m = ChatMessage::user(WRITE_UP);
    ask.push(m.clone());
    let reply = backend.chat(model, &ask, &[], opts, |_| {}).await.ok()?;
    let text = super::visible(&reply.content);
    if text.trim().is_empty() {
        return None;
    }
    Some((m, reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_warns_once_five_turns_before_the_last() {
        let warned: Vec<usize> = (0..40).filter(|s| should_warn(*s, 40)).collect();
        assert_eq!(warned, vec![35]);
        // Too few turns to spare five for writing up.
        assert!((0..8).all(|s| !should_warn(s, 8)));
        assert!(warning(5, 40).contains("5 model turns left of 40"));
        assert!(stopped(40, true).contains("kept as its answer"));
    }
}
