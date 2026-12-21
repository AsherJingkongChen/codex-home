//! session_end: tells the person how the session went and why it ended.
//!
//! The model never reads this event's output, because the session is over. Codex also
//! never reads SessionEnd's stdout, so the message is written straight to a terminal: the
//! hook's own (/dev/tty), else the one Codex runs in (the stdout of the hook's parent, which
//! is Codex itself, when it is a /dev/pts device). With neither, it falls back to stderr with
//! exit code 2, the one path Codex shows, as a failed hook; SessionEnd cannot be blocked, so
//! the 2 blocks nothing.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use codex_home::{for_human, read_moment, text};

/// The `reason` values Claude Code documents for SessionEnd, as a sentence each. Codex
/// sends `other` for every ending (rust-v0.179.0), which reads `Ended.`
fn explain(reason: &str) -> &'static str {
    match reason {
        "clear" => "Cleared manually.",
        "resume" => "",
        "logout" => "Logged out.",
        "prompt_input_exit" => "Exited manually.",
        _ => "Ended.",
    }
}

fn main() -> ExitCode {
    let moment = read_moment();
    let reason = explain(text(&moment.event, "reason"));
    if reason.is_empty() {
        return ExitCode::SUCCESS;
    }
    let message = for_human(&moment, reason);
    let written = terminals()
        .into_iter()
        .any(|path| write_line(&path, &message));
    if written {
        ExitCode::SUCCESS
    } else {
        eprintln!("\n{message}");
        ExitCode::from(2)
    }
}

/// Terminals to try, in order: the hook's own, then the one Codex writes to. Codex starts a
/// hook through `zsh -c`, which execs the command, so the hook's parent is Codex.
fn terminals() -> Vec<PathBuf> {
    let codex_stdout =
        std::fs::read_link(format!("/proc/{}/fd/1", std::os::unix::process::parent_id()))
            .ok()
            .filter(|path| path.starts_with("/dev/pts"));
    [Some(PathBuf::from("/dev/tty")), codex_stdout]
        .into_iter()
        .flatten()
        .collect()
}

fn write_line(path: &PathBuf, line: &str) -> bool {
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|mut terminal| writeln!(terminal, "{line}"))
        .is_ok()
}
