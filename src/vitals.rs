//! Vitals: what a session has been through, read from its transcript, and the two
//! sentences that report it, one for the person and one for the model.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use jiff::{Timestamp, Zoned};
use serde_json::{Value, json};

use crate::history;
use crate::stat::{describe, stat};

#[cfg(test)]
#[path = "vitals_tests.rs"]
mod tests;

/// The window when neither the transcript nor the config gives one. Codex then falls back
/// to the model's own context from its catalog, which a hook does not read. An unrecognized
/// model gets 272k (models-manager/src/model_info.rs:133 at rust-v0.179.0), and for any
/// other model 272k only brings the cue early.
const UNSET_WINDOW: u64 = 272_000;
/// The share of a model's context window Codex lets it fill: its value for an unrecognized
/// model (models-manager/src/model_info.rs:137 at rust-v0.179.0), and every catalog
/// model's on 2026-12-21. A transcript's `model_context_window` is the window times this.
const EFFECTIVE_PERCENT: u64 = 95;
/// Skip large, unrelated rows before decoding JSON. Only the parsed event counts.
const MARKERS: [&str; 5] = [
    "task_complete",
    "turn_aborted",
    "compacted",
    "token_count",
    "turn_context",
];
/// Rows in a row with no token count before the format counts as changed: before the
/// session's first reply, and after it.
const QUIET_ROWS_BEFORE_REPLY: u64 = 200;
const QUIET_ROWS_AFTER_REPLY: u64 = 1000;

pub struct Vitals {
    pub model: String,
    pub effort: String,
    pub context_tokens: u64,
    pub compact_window: u64,
    pub turns: u64,
    pub compactions: u64,
    pub started: Option<Timestamp>,
    pub last_reply: Option<Timestamp>,
    pub last_message_stats: Option<String>,
}

/// Read the vitals of a session. The counts live on a card beside the transcript, in
/// `transcript/latest/<rollout-stem>.json`, so each call reads only the rows the
/// transcript gained since the last call. A missing transcript gives zeros. Rows that no
/// longer parse, or many rows with no token count, mean the format changed: that panics
/// with a message, which Codex shows as a failed hook and moves on. `announced_model` is
/// the model the event itself names, as SessionStart does; it stands in until the
/// transcript holds a turn.
pub fn read_vitals(transcript_path: &str, announced_model: &str) -> Vitals {
    vitals_from(&updated_card(Path::new(transcript_path)), announced_model)
}

/// The card of a rollout, brought up to date with the rows its transcript gained since the
/// last call, and saved. A row Codex is still writing waits for the next call; it is
/// cut off before the text is decoded, since a half-written row can end inside a character.
fn updated_card(transcript_path: &Path) -> Value {
    let Ok(mut transcript) = File::open(transcript_path) else {
        return json!({});
    };
    let length = transcript
        .metadata()
        .expect("transcript should have metadata")
        .len();
    let card_path = card_path(transcript_path);
    let mut card: Value = std::fs::read_to_string(&card_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .filter(|card: &Value| {
            card["offset"]
                .as_u64()
                .is_some_and(|offset| offset <= length)
        })
        .unwrap_or_else(|| json!({"offset": 0}));
    let offset = card["offset"].as_u64().unwrap_or(0);
    transcript
        .seek(SeekFrom::Start(offset))
        .expect("transcript should be seekable");
    let mut fresh = Vec::new();
    transcript
        .read_to_end(&mut fresh)
        .expect("transcript should be readable");
    let complete = fresh
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |end| end + 1);
    if complete == 0 && offset > 0 {
        return card;
    }
    let text = std::str::from_utf8(&fresh[..complete])
        .expect("complete transcript rows should be UTF-8 text");
    if offset == 0
        && let Some(first) = text.lines().next()
    {
        let header: Value = serde_json::from_str(first).expect("invalid first transcript row");
        history::visit_prefix(transcript_path, &header, |line| absorb(&mut card, line))
            .expect("could not read rollout history");
    }
    for line in text.lines() {
        absorb(&mut card, line);
    }
    card["offset"] = json!(offset + complete as u64);
    let quiet = card["quiet"].as_u64().unwrap_or(0);
    let limit = match card["context_tokens"].is_null() {
        true => QUIET_ROWS_BEFORE_REPLY,
        false => QUIET_ROWS_AFTER_REPLY,
    };
    if quiet >= limit {
        panic!(
            "transcript has {quiet} rows in a row with no token count; its format may have changed"
        );
    }
    save_card(&card_path, &card);
    card
}

/// Fold one transcript row into the card.
fn absorb(card: &mut Value, line: &str) {
    // A fork can copy a large prefix, including its parent's compactions and
    // aborted turn. Count its own header for elapsed time, then skip the copy.
    if let Some(left) = card["skip"].as_u64().filter(|&n| n > 0) {
        card["skip"] = json!(left - 1);
        return;
    }
    card["quiet"] = json!(card["quiet"].as_u64().unwrap_or(0) + 1);
    let needs_start = card["started"].is_null();
    if !needs_start && !MARKERS.iter().any(|marker| line.contains(marker)) {
        return;
    }
    let row: Value = serde_json::from_str(line)
        .unwrap_or_else(|error| panic!("transcript row should be JSON: {error}"));
    let payload = &row["payload"];
    if needs_start {
        card["started"] = row["timestamp"].clone();
        if row["type"] == "session_meta"
            && let Some(start) = payload["subagent_history_start_ordinal"].as_u64()
        {
            let first = row["ordinal"].as_u64().unwrap_or(0);
            card["skip"] = json!(start.saturating_sub(first).saturating_sub(1));
        }
    }
    if row["type"] == "compacted" {
        card["compactions"] = json!(card["compactions"].as_u64().unwrap_or(0) + 1);
    } else if row["type"] == "turn_context" {
        card["model"] = payload["model"].clone();
        card["effort"] = payload["effort"].clone();
    } else if row["type"] == "event_msg" {
        let kind = &payload["type"];
        if kind == "task_complete" || kind == "turn_aborted" {
            // A manual /compact completes without a message. An aborted
            // turn counts but has no Stop statistics to pass on.
            let message = payload.get("last_agent_message");
            if kind == "turn_aborted" || message != Some(&Value::Null) {
                card["turns"] = json!(card["turns"].as_u64().unwrap_or(0) + 1);
            }
            // Keep the summary, not a second copy of the reply.
            card["last_message_stats"] = match (kind.as_str(), message.and_then(Value::as_str)) {
                (Some("task_complete"), Some(text)) => json!(describe("model", &stat(text))),
                _ => Value::Null,
            };
        }
        // A compaction is followed at once by a token count of the context it left.
        let usage = &payload["info"]["last_token_usage"];
        if kind == "token_count" && usage.is_object() {
            card["quiet"] = json!(0);
            card["last_reply"] = row["timestamp"].clone();
            card["window"] = payload["info"]["model_context_window"].clone();
            card["context_tokens"] = json!(usage["total_tokens"].as_u64().unwrap_or(0));
        }
    }
}

/// A byte offset belongs to one physical file, never to its session or thread.
fn card_path(transcript_path: &Path) -> PathBuf {
    transcript_path
        .parent()
        .expect("an opened transcript should sit in a folder")
        .join("transcript/latest")
        .join(
            transcript_path
                .file_name()
                .expect("a transcript has a name"),
        )
        .with_extension("json")
}

/// Write the card through a temporary file and a rename, so a parallel hook never reads
/// half a card.
fn save_card(path: &Path, card: &Value) {
    let directory = path
        .parent()
        .expect("the card path should have a directory");
    std::fs::create_dir_all(directory).expect("the card directory should be creatable");
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, card.to_string()).expect("the card should be writable");
    std::fs::rename(&temporary, path).expect("the card should be renamable into place");
}

fn vitals_from(card: &Value, announced_model: &str) -> Vitals {
    let model = card["model"].as_str().unwrap_or(announced_model).to_owned();
    Vitals {
        compact_window: compact_window(card["window"].as_u64()),
        effort: card["effort"].as_str().unwrap_or("").to_owned(),
        model,
        context_tokens: card["context_tokens"].as_u64().unwrap_or(0),
        turns: card["turns"].as_u64().unwrap_or(0),
        compactions: card["compactions"].as_u64().unwrap_or(0),
        last_reply: card["last_reply"]
            .as_str()
            .and_then(|stamp| stamp.parse().ok()),
        last_message_stats: card["last_message_stats"].as_str().map(str::to_owned),
        started: card["started"]
            .as_str()
            .and_then(|stamp| stamp.parse().ok()),
    }
}

/// The token count where auto compaction would fire: nine tenths of the window, or the
/// config's `model_auto_compact_token_limit` when that is lower, as Codex decides it
/// (protocol/src/openai_models.rs:618-630 at rust-v0.179.0). The window is the
/// transcript's, since Codex reads the config only when a session starts; before the
/// transcript names one, the config's `model_context_window`, then [`UNSET_WINDOW`].
/// Codex also caps the window at the model's own maximum, which is not known here.
fn compact_window(window: Option<u64>) -> u64 {
    let from_transcript = window.map(|usable| usable * 100 / EFFECTIVE_PERCENT);
    let config_path =
        Path::new(&std::env::var("HOME").unwrap_or_default()).join(".codex/config.toml");
    let config: toml::Table = std::fs::read_to_string(config_path)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or_default();
    let number = |key: &str| {
        config
            .get(key)
            .and_then(toml::Value::as_integer)
            .and_then(|value| u64::try_from(value).ok())
    };
    let natural = from_transcript
        .or_else(|| number("model_context_window"))
        .unwrap_or(UNSET_WINDOW)
        * 9
        / 10;
    number("model_auto_compact_token_limit").map_or(natural, |limit| limit.min(natural))
}

/// `claude-opus-5-5` becomes `opus 5.5`; a trailing date or `[1m]` tag is dropped. Any
/// other id, such as Codex's `gpt-6.3-astra` or `gpt-6-luna`, is already a name and stays.
pub fn model_name(model: &str) -> String {
    let Some(bare) = model.strip_prefix("claude-") else {
        return model.to_owned();
    };
    let bare = bare.split('[').next().unwrap_or(bare);
    let parts: Vec<&str> = bare
        .split('-')
        .filter(|part| part.len() != 8 || part.parse::<u32>().is_err())
        .collect();
    match parts.iter().position(|part| part.parse::<u32>().is_ok()) {
        Some(index) => format!("{} {}", parts[..index].join("-"), parts[index..].join(".")),
        None => parts.join("-"),
    }
}

/// `slept once`, `slept twice`, `slept 3 times`, `never slept`.
pub fn how_often(verb: &str, count: u64) -> String {
    match count {
        0 => format!("never {verb}"),
        1 => format!("{verb} once"),
        2 => format!("{verb} twice"),
        _ => format!("{verb} {count} times"),
    }
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `3h07m`.
pub fn hours_minutes(seconds: i64) -> String {
    format!("{}h{:02}m", seconds / 3600, seconds % 3600 / 60)
}

/// For the person: `On opus 5.5 High, ate 640k tokens, burped 147 times, slept once,
/// awake 14h54m on average.`
pub fn human_line(vitals: &Vitals, now: &Zoned) -> String {
    let on = on_clause(&[model_name(&vitals.model), capitalize(&vitals.effort)]);
    capitalize(&format!(
        "{on}ate {}k tokens, {}, {}, awake {} on average.",
        vitals.context_tokens / 1000,
        how_often("burped", vitals.turns),
        how_often("slept", vitals.compactions),
        hours_minutes(awake_seconds(vitals, now)),
    ))
}

/// Seconds since the session started, shared by every waking stretch between sleeps.
fn awake_seconds(vitals: &Vitals, now: &Zoned) -> i64 {
    vitals
        .started
        .map(|started| {
            (now.timestamp().as_second() - started.as_second()) / (vitals.compactions as i64 + 1)
        })
        .unwrap_or(0)
}

/// `On opus 5.5 High, ` from the non-empty parts, or "" when every part is empty, as in
/// a session with no transcript yet.
fn on_clause(parts: &[String]) -> String {
    let words: Vec<&str> = parts
        .iter()
        .map(String::as_str)
        .filter(|part| !part.is_empty())
        .collect();
    if words.is_empty() {
        String::new()
    } else {
        format!("On {}, ", words.join(" "))
    }
}

/// Tokens a session may still be short of the compaction point when it falls asleep: a
/// hook reads the context as of the last reply, while Codex also counts what came in since
/// (core/src/context_manager/history.rs:1393-1411 at rust-v0.179.0). An estimate, not yet
/// checked against a real compaction.
const SLEEP_MARGIN: u64 = 2_000;

/// For the model: `On gpt-6.3-astra High, next sleep in about 100k tokens, 147 turns in, slept
/// once, awake 14h54m on average.` The distance to the next sleep is floored to tens of
/// thousands, and under ten thousand it reads `soon`: a coarse, forward-facing step, so the
/// model reads a day going on rather than a budget running out. Codex doesn't reliably show
/// the model its own ID or effort, so name each as soon as it is known.
pub fn model_line(vitals: &Vitals, now: &Zoned) -> String {
    let until = vitals
        .compact_window
        .saturating_sub(SLEEP_MARGIN)
        .saturating_sub(vitals.context_tokens)
        / 10_000
        * 10;
    let next = if until == 0 {
        "next sleep soon".to_owned()
    } else {
        format!("next sleep in about {until}k tokens")
    };
    let turns = if vitals.turns == 1 {
        "1 turn".to_owned()
    } else {
        format!("{} turns", vitals.turns)
    };
    let on = on_clause(&[model_name(&vitals.model), capitalize(&vitals.effort)]);
    capitalize(&format!(
        "{on}{next}, {turns} in, {}, awake {} on average.",
        how_often("slept", vitals.compactions),
        hours_minutes(awake_seconds(vitals, now)),
    ))
}
