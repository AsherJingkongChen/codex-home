//! session_end: tells the person how the session went and why it ended.
//!
//! The model never reads this event's output, because the session is over. Codex also
//! never reads SessionEnd's stdout, so the message is written straight to a terminal: the
//! hook's own (/dev/tty), else the one Codex runs in (the stdout of the hook's parent, which
//! is Codex itself, when it is a /dev/pts device). With neither, it falls back to stderr with
//! exit code 2, the one path Codex shows, as a failed hook; SessionEnd cannot be blocked, so
//! the 2 blocks nothing.
//!
//! Codex draws on the terminal's alternate screen and leaves it when it closes, which takes
//! anything written there along, and it closes only after this hook returns. So the line is
//! left to a writer of its own, this binary started again, which waits for Codex to let go
//! of the terminal and then writes it where Codex's screen was.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use codex_home::{for_human, read_moment, text};

/// The argument that starts this binary as the writer, followed by Codex's pid, the
/// terminal, and the line.
const WRITER: &str = "--after-codex";

/// How long the writer waits for Codex to close: it closes within a second of SessionEnd
/// (measured 2026-12-21). A Codex still open after this ended a session without closing, and
/// a line would only break its screen, so the writer gives up.
const CLOSE_WAIT: Duration = Duration::from_secs(5);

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
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 5 && args[1] == WRITER {
        write_after_close(&args[2], &args[3], &args[4]);
        return ExitCode::SUCCESS;
    }
    let moment = read_moment();
    let reason = explain(text(&moment.event, "reason"));
    if reason.is_empty() {
        return ExitCode::SUCCESS;
    }
    let message = for_human(&moment, reason);
    let written = terminals()
        .into_iter()
        .any(|path| write_later(&path, &message));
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

/// Start the writer for this terminal, when it opens now. The writer has a process group
/// of its own, out of reach of anything Codex does to the hook's, and none of the hook's
/// pipes, so Codex does not wait for it.
fn write_later(path: &PathBuf, line: &str) -> bool {
    OpenOptions::new().write(true).open(path).is_ok()
        && std::env::current_exe()
            .and_then(|binary| {
                Command::new(binary)
                    .arg(WRITER)
                    .arg(std::os::unix::process::parent_id().to_string())
                    .arg(path)
                    .arg(line)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .process_group(0)
                    .spawn()
            })
            .is_ok()
}

/// The writer: wait until Codex lets go of its output, which it does as it exits, then
/// write the line. Gives up after [`CLOSE_WAIT`].
fn write_after_close(codex: &str, path: &str, line: &str) {
    let output = format!("/proc/{codex}/fd/1");
    let start = Instant::now();
    while std::fs::read_link(&output).is_ok() {
        if start.elapsed() > CLOSE_WAIT {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    write_line(&PathBuf::from(path), line);
}

fn write_line(path: &PathBuf, line: &str) -> bool {
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|mut terminal| writeln!(terminal, "{line}"))
        .is_ok()
}
