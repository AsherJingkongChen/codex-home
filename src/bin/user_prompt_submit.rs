//! user_prompt_submit: describes the prompt Yilan just sent, by the numbers in [`stat`], to
//! the person and the model alike. Codex runs it only for what the person types, never for
//! a message between agents, so every prompt it sees is his. The model also gets its own
//! last message described, as the person read it at Stop: what Codex takes from Stop never
//! enters the conversation, so this is where the model reads it, at the same moment it would
//! in Claude Code.

use std::process::ExitCode;

use codex_home::stat::{describe, stat};
use codex_home::{for_human, for_model, merge, read_moment, send, text, to_human, to_model};

fn main() -> ExitCode {
    let moment = read_moment();
    let sentence = describe("human", &stat(text(&moment.event, "prompt")));
    let with_reply = match &moment.vitals.last_message_stats {
        Some(reply) => format!("{reply}\n{sentence}"),
        None => sentence.clone(),
    };
    send(merge([
        to_human(for_human(&moment, &sentence)),
        to_model(&moment.event, for_model(&moment, &with_reply)),
    ]))
}
