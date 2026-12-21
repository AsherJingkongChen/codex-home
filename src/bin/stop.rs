//! stop: describes the model's last message in one `stopReason`. Only the person reads it:
//! what Codex takes from Stop never enters the conversation, so `user_prompt_submit` hands
//! the model the same description when the next prompt comes. `continue: false` only unlocks
//! `stopReason`: the turn is ending anyway, and a block would cost one more model call.

use std::process::ExitCode;

use codex_home::stat::{describe, stat};
use codex_home::{for_human, merge, read_moment, send, text, top};

fn main() -> ExitCode {
    let moment = read_moment();
    let sentence = describe(
        "model",
        &stat(text(&moment.event, "last_assistant_message")),
    );
    send(merge([
        top("continue", false),
        top("stopReason", for_human(&moment, &sentence)),
    ]))
}
