//! post_tool_use: after every tool call, marks the time and the vitals for the model. Codex
//! has no batch event, so each call gets the mark, and the last one before a reply is when
//! the turn was handed in. After an apply_patch it also tells which files the patch touched
//! and how many lines each gained and lost, counted from the patch: Codex hands a hook no
//! structured result, and a patch carries no line numbers. Only the model reads it: Codex
//! draws every `systemMessage` under the tool's own row on the person's screen, where the
//! call itself already shows.

use std::process::ExitCode;

use codex_home::stat::amount;
use codex_home::{for_model, read_moment, send, text, to_model};

/// The file name alone: the model knows which file it just touched, and the person sees
/// the tool call, so the folders only lengthen the line.
fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// One sentence for each file a patch touched, in the patch's order. `*** Update File:`,
/// `*** Add File:`, or `*** Delete File:` opens a file, `@@` opens another place in it, and
/// a row that opens with `+` or `-` is a line added or removed; the rows of a new file all
/// open with `+`. Any other row, `*** Move to:` included, is context or the patch's own.
fn patched(patch: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut open: Option<(&str, &str)> = None;
    let (mut places, mut added, mut removed) = (0, 0, 0);
    for row in patch.lines().chain(["*** End Patch"]) {
        let next = ["Update", "Add", "Delete"]
            .into_iter()
            .find_map(|kind| Some((kind, row.strip_prefix(&format!("*** {kind} File: "))?)));
        if next.is_some() || row == "*** End Patch" {
            if let Some((kind, path)) = open.take() {
                let path = name(path);
                sentences.push(match kind {
                    "Add" => write(path, added),
                    "Delete" => format!("Deleted {path}."),
                    _ => edit(path, places, added, removed),
                });
            }
            open = next;
            (places, added, removed) = (0, 0, 0);
        } else if row.starts_with("@@") {
            places += 1;
        } else if row.starts_with('+') {
            added += 1;
        } else if row.starts_with('-') {
            removed += 1;
        }
    }
    sentences
}

/// `Edited SKILL.md, adding 7 lines and removing 6.`, or `Edited SKILL.md in 3 places, …`
/// when the patch changed it in more than one.
fn edit(path: &str, places: usize, added: usize, removed: usize) -> String {
    let places = match places {
        0 | 1 => String::new(),
        count => format!(" in {count} places"),
    };
    format!(
        "Edited {path}{places}, adding {} and removing {removed}.",
        amount(added, "line"),
    )
}

/// `Created README.md with 120 lines.`
fn write(path: &str, lines: usize) -> String {
    format!("Created {path} with {}.", amount(lines, "line"))
}

fn main() -> ExitCode {
    let moment = read_moment();
    let event = &moment.event;
    let sentence = match text(event, "tool_name") {
        "apply_patch" => {
            patched(event.input["tool_input"]["command"].as_str().unwrap_or("")).join(" ")
        }
        _ => String::new(),
    };
    send(to_model(event, for_model(&moment, &sentence)))
}
