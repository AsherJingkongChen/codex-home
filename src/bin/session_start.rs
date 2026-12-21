//! session_start: tells the person and the model what kind of start this is, with the details
//! the event and its transcript carry that the header and vitals line do not already say.

use std::process::ExitCode;

use codex_home::vitals::hours_minutes;
use codex_home::{
    Moment, for_human, for_model, merge, read_moment, send, text, to_human, to_model,
};
use jiff::Timestamp;
use serde_json::Value;

/// How long a prompt cache lives in Codex: 30 minutes, the default its client asks for
/// (`prompt_cache_ttl: None`, app-server/src/request_processors/turn_processor.rs:824 at
/// rust-v0.179.0).
const CACHE_SECONDS: i64 = 30 * 60;

/// The `source` values Codex documents for SessionStart, as a sentence each.
fn explain(source: &str) -> &'static str {
    match source {
        "startup" => "Started.",
        "resume" => "Resumed.",
        "clear" => "Reset.",
        "compact" => "Compacted.",
        "fork" => "Forked.",
        _ => "Started.",
    }
}

fn cache_state(expired: bool) -> String {
    match expired {
        true => "The prompt cache has likely expired.",
        false => "The prompt cache is likely still warm.",
    }
    .to_owned()
}

/// When the last reply was: the time of the transcript's last token count, which every
/// reply writes. A start runs before its turn's first request, so none of its own is there.
fn last_reply(moment: &Moment) -> Option<Timestamp> {
    std::fs::read_to_string(text(&moment.event, "transcript_path"))
        .ok()?
        .lines()
        .rev()
        .find(|line| line.contains(r#""type":"token_count""#) && line.contains("last_token_usage"))
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .and_then(|row| row["timestamp"].as_str()?.parse().ok())
}

/// The time since the last reply and what it means for the prompt cache, one sentence each.
/// Codex sends neither, so both come from the transcript; none before the first reply, and
/// none after a compaction, which has just written the history anew.
fn details(moment: &Moment) -> Vec<String> {
    let seconds = match text(&moment.event, "source") {
        "compact" => None,
        _ => last_reply(moment).map(|time| moment.now.timestamp().duration_since(time).as_secs()),
    };
    [
        seconds.map(|seconds| format!("Last reply {} ago.", hours_minutes(seconds))),
        seconds.map(|seconds| cache_state(seconds >= CACHE_SECONDS)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn main() -> ExitCode {
    let moment = read_moment();
    let sentence = std::iter::once(explain(text(&moment.event, "source")).to_owned())
        .chain(details(&moment))
        .collect::<Vec<_>>()
        .join(" ");
    send(merge([
        to_human(for_human(&moment, &sentence)),
        to_model(&moment.event, for_model(&moment, &sentence)),
    ]))
}
