//! user_prompt_submit: describes the prompt Yilan just sent, by the numbers in [`stat`], to
//! the person and the model alike. Codex runs it only for what the person types, never for
//! a message between agents, so every prompt it sees is his.

use std::process::ExitCode;

use codex_home::stat::{describe, stat};
use codex_home::{for_human, for_model, merge, read_moment, send, text, to_human, to_model};

fn main() -> ExitCode {
    let moment = read_moment();
    let sentence = describe("human", &stat(text(&moment.event, "prompt")));
    send(merge([
        to_human(for_human(&moment, &sentence)),
        to_model(&moment.event, for_model(&moment, &sentence)),
    ]))
}
