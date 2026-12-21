//! user_prompt_submit: describes the prompt Yilan just sent, by the numbers in [`stat`], to
//! the person and the model alike. Codex runs it only for what the person types, never for
//! a message between agents, so every prompt it sees is his. The model also gets its own
//! last message described, as the person read it at Stop: what Codex takes from Stop never
//! enters the conversation, so this is where the model reads it, at the same moment it would
//! in Claude Code.

use std::process::ExitCode;

use serde_json::Value;

use codex_home::stat::{describe, stat};
use codex_home::{
    Moment, for_human, for_model, merge, read_moment, send, text, to_human, to_model,
};

/// The model's message that ended the last turn, from the `task_complete` row the transcript
/// gets when a turn ends. None before the first turn ends, and none when the last turn was
/// cut short (`turn_aborted`), since Stop did not run for that one either.
fn last_assistant_message(moment: &Moment) -> Option<String> {
    let transcript = std::fs::read_to_string(text(&moment.event, "transcript_path")).ok()?;
    let line = transcript.lines().rev().find(|line| {
        line.contains(r#""type":"task_complete""#) || line.contains(r#""type":"turn_aborted""#)
    })?;
    let row: Value = serde_json::from_str(line).ok()?;
    row["payload"]["last_agent_message"]
        .as_str()
        .map(str::to_owned)
}

fn main() -> ExitCode {
    let moment = read_moment();
    let sentence = describe("human", &stat(text(&moment.event, "prompt")));
    let with_reply = last_assistant_message(&moment)
        .map(|message| describe("model", &stat(&message)))
        .into_iter()
        .chain([sentence.clone()])
        .collect::<Vec<_>>()
        .join("\n");
    send(merge([
        to_human(for_human(&moment, &sentence)),
        to_model(&moment.event, for_model(&moment, &with_reply)),
    ]))
}
