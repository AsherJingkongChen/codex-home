//! codex-home: hooks for the Codex residents of this house.
//!
//! Every hook event gets its own binary in `src/bin/`, named after the event in snake case.
//! A binary knows its event, so it knows who reads each field it returns; event-specific
//! fields (a Stop block, a PreToolUse deny) are written in that binary.
//!
//! This library is the station every binary shares. [`read_event`], [`read_moment`], and
//! [`send`] are its ends, the only functions that touch the outside world; everything
//! between them is a plain function from values to values.
//!
//! Output goes four ways. Every piece is placed by [`top`] or [`specific`], and [`merge`]
//! joins the pieces into the one object Codex reads.
//!
//! | direction | piece                         | field                                       |
//! |-----------|-------------------------------|---------------------------------------------|
//! | person    | [`to_human`]                  | `systemMessage`                             |
//! | model     | [`to_model`]                  | `hookSpecificOutput.additionalContext`      |
//! | system    | [`top`], [`specific`]         | `decision`, `continue`, `updatedInput`, ... |
//! | air       | none                          | nothing on stdout                           |
//!
//! [`for_human`] and [`for_model`] write the text: the same [`header`], a line from
//! [`vitals`] for that reader, then the binary's own sentence. Output that is not JSON
//! (exit code 2, a terminal write at SessionEnd) stays in the binary that needs it.

pub mod stat;
pub mod vitals;

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use jiff::Zoned;
use serde_json::{Map, Value};

use vitals::{Vitals, human_line, model_line, read_vitals};

/// One JSON object of hook output, or a piece of one.
pub type Output = Map<String, Value>;

/// One hook call, as Codex sent it on stdin.
pub struct Event {
    pub name: String,
    pub input: Value,
}

/// Everything a hook reads from outside, gathered once: the event, the clock, the vitals.
pub struct Moment {
    pub event: Event,
    pub now: Zoned,
    pub vitals: Vitals,
}

/// Read the event from stdin. Panics with a message when stdin is not a JSON object with
/// `hook_event_name`, which Codex reports as a failed hook and moves on.
pub fn read_event() -> Event {
    let mut raw = String::new();
    std::io::stdin()
        .read_to_string(&mut raw)
        .expect("stdin should be readable");
    let input: Value = serde_json::from_str(&raw).expect("stdin should be one JSON object");
    let name = input["hook_event_name"]
        .as_str()
        .expect("the event should carry hook_event_name");
    Event {
        name: name.into(),
        input,
    }
}

/// Read the event, the clock, and the session's vitals. Reading the vitals brings the
/// session's card up to date, so a binary that prints none of them reads the event alone.
pub fn read_moment() -> Moment {
    let event = read_event();
    let vitals = read_vitals(
        text(&event, "session_id"),
        text(&event, "transcript_path"),
        text(&event, "model"),
    );
    Moment {
        event,
        now: Zoned::now(),
        vitals,
    }
}

/// A string field of the event input, or "" when it is missing.
pub fn text<'a>(event: &'a Event, key: &str) -> &'a str {
    event.input[key].as_str().unwrap_or("")
}

/// The shared opening of every message:
/// `SessionStart:startup says: claude-home-bf6f8f2a (Thu 10-29 01:50:09 +08):`.
/// The project is where the session started (its `cwd`, which a `cd` in a command does not
/// move). The event name opens it, with the source or the tool it fired for, in the words
/// Claude Code shows the person: Codex names the event to neither the model nor the person.
pub fn header(moment: &Moment) -> String {
    let event = &moment.event;
    let matcher = ["source", "tool_name"]
        .into_iter()
        .map(|key| text(event, key))
        .find(|value| !value.is_empty())
        .map_or(String::new(), |value| format!(":{value}"));
    let project = Path::new(text(event, "cwd"))
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let id: String = text(event, "session_id").chars().take(8).collect();
    format!(
        "{}{matcher} says: {project}-{id} ({}):",
        event.name,
        stamp(&moment.now)
    )
}

/// The house time format: `Thu 10-29 01:50:09 +08`, with the minutes of the offset only
/// when the zone has them. The weekday is there because a model has no calendar of its own
/// to find it from the date.
pub fn stamp(time: &Zoned) -> String {
    let offset = time.offset().seconds();
    let zone = match offset % 3600 {
        0 => format!("{:+03}", offset / 3600),
        _ => time.strftime("%:z").to_string(),
    };
    format!("{} {zone}", time.strftime("%a %m-%d %H:%M:%S"))
}

/// `header line`, then the binary's own sentence on the next line when it has one.
/// Codex gives the model the context bare and shows the person's message under a bare hook
/// line (`↳ Hook · `), so the header is what marks who speaks.
fn compose(moment: &Moment, line: &str, sentence: &str) -> String {
    match sentence {
        "" => format!("{} {line}", header(moment)),
        _ => format!("{} {line}\n{sentence}", header(moment)),
    }
}

/// Text for the model: header, the model's vitals line, then the sentence.
pub fn for_model(moment: &Moment, sentence: &str) -> String {
    compose(moment, &model_line(&moment.vitals, &moment.now), sentence)
}

/// Text for the person: header, the person's vitals line, then the sentence.
pub fn for_human(moment: &Moment, sentence: &str) -> String {
    compose(moment, &human_line(&moment.vitals, &moment.now), sentence)
}

/// A top-level output field, such as `systemMessage`, `decision`, or `continue`.
pub fn top(field: &str, value: impl Into<Value>) -> Output {
    Output::from_iter([(field.to_owned(), value.into())])
}

/// A field inside `hookSpecificOutput`, such as `additionalContext`, `updatedInput`, or
/// `permissionDecision`, tagged with the event name Codex expects beside it.
pub fn specific(event: &Event, field: &str, value: impl Into<Value>) -> Output {
    let inner = Output::from_iter([
        ("hookEventName".to_owned(), event.name.clone().into()),
        (field.to_owned(), value.into()),
    ]);
    top("hookSpecificOutput", inner)
}

/// A message for the person at the terminal; the model does not see it.
pub fn to_human(text: impl Into<String>) -> Output {
    top("systemMessage", text.into())
}

/// Context for the model, attached to its next call.
pub fn to_model(event: &Event, text: impl Into<String>) -> Output {
    specific(event, "additionalContext", text.into())
}

/// Join output pieces into one object. Objects under the same key, such as two
/// `hookSpecificOutput` pieces, are joined field by field; otherwise a later piece wins.
pub fn merge(pieces: impl IntoIterator<Item = Output>) -> Output {
    pieces.into_iter().fold(Output::new(), join)
}

fn join(mut whole: Output, piece: Output) -> Output {
    for (key, value) in piece {
        match (whole.get_mut(&key), value) {
            (Some(Value::Object(inner)), Value::Object(more)) => inner.extend(more),
            (_, value) => {
                whole.insert(key, value);
            }
        }
    }
    whole
}

/// Print the output, if any, and return the exit code to end the process with.
pub fn send(output: Output) -> ExitCode {
    if !output.is_empty() {
        println!("{}", Value::Object(output));
    }
    ExitCode::SUCCESS
}
