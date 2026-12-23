//! Follow Codex's immutable rollout prefixes on a cold read. A session ID is
//! shared across agents, and a thread ID can survive a change of rollout.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Only the leading session_meta describes this file. A fork can contain
/// copies of other rollouts' metadata immediately after its own header.
/// Attached threads may instead reference their parent's history by
/// ordinal. Follow reverts within the child, but stop at its fork point.
fn base(header: &Value) -> Option<&Value> {
    let meta = &header["payload"];
    let parent = &meta["history_base"];
    if header["type"] != "session_meta" || parent.is_null() {
        return None;
    }
    if meta["attached_thread"] == true
        && let Some(end) = parent["end_ordinal_exclusive"].as_u64()
        && meta["forked_from_ordinal_exclusive"]
            .as_u64()
            .is_some_and(|fork| end <= fork)
    {
        return None;
    }
    Some(parent)
}

/// Codex HistoryPosition.thread_id names the *rollout*. The first file uses
/// the thread ID; later filenames append an underscore and the rollout ID.
fn index(dir: &Path, files: &mut HashMap<String, PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() && entry.file_name() != "transcript" {
            index(&entry.path(), files)?;
        } else if kind.is_file() {
            let name = entry.file_name();
            let Some(name) = name.to_str().and_then(|s| s.strip_prefix("rollout-")) else {
                continue;
            };
            let plain = name.strip_suffix(".zst").unwrap_or(name);
            // YYYY-MM-DDThh-mm-ss followed by a dash and the IDs.
            let Some(ids) = plain
                .strip_suffix(".jsonl")
                .and_then(|s| s.get(19..))
                .and_then(|suffix| suffix.strip_prefix('-'))
            else {
                continue;
            };
            let id = ids.split_once('_').map_or(ids, |(_, id)| id);
            // A plain rollout can coexist with its compressed copy.
            if plain == name || !files.contains_key(id) {
                files.insert(id.to_owned(), entry.path());
            }
        }
    }
    Ok(())
}

fn rollouts(path: &Path) -> io::Result<HashMap<String, PathBuf>> {
    let mut files = HashMap::new();
    if let Some(home) = path
        .ancestors()
        .find(|p| {
            matches!(
                p.file_name().and_then(|s| s.to_str()),
                Some("sessions" | "archived_sessions")
            )
        })
        .and_then(Path::parent)
    {
        for dir in ["archived_sessions", "sessions"] {
            let dir = home.join(dir);
            if dir.is_dir() {
                index(&dir, &mut files)?;
            }
        }
    } else if let Some(dir) = path.parent() {
        index(dir, &mut files)?;
    }
    Ok(files)
}

/// The byte cutoff applies to the decoded file, not the compressed stream.
fn open(path: &Path) -> io::Result<Box<dyn Read>> {
    let file = File::open(path)?;
    if path.extension().is_some_and(|x| x == "zst") {
        Ok(Box::new(zstd::Decoder::new(file)?))
    } else {
        Ok(Box::new(file))
    }
}

/// Read oldest first, never borrowing a parent's live card or its later tail.
/// A broken link must not become a cached zero at the start of a new history.
pub fn visit_prefix(path: &Path, first: &Value, mut visit: impl FnMut(&str)) -> io::Result<()> {
    let Some(mut parent) = base(first).cloned() else {
        return Ok(());
    };
    let files = rollouts(path)?;
    let mut seen = HashSet::new();
    let mut chain = Vec::new();
    let mut ordinal = loop {
        let id = parent["thread_id"]
            .as_str()
            .expect("history_base needs a rollout ID");
        let file = files
            .get(id)
            .unwrap_or_else(|| panic!("missing parent rollout {id}"));
        assert!(
            file != path && seen.insert(file),
            "cycle in rollout history at {id}"
        );
        let end = parent["end_byte_offset"]
            .as_u64()
            .expect("history_base needs a byte cutoff");
        let mut reader = BufReader::new(open(file)?.take(end));
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let meta: Value = serde_json::from_str(&header)?;
        assert_eq!(meta["type"], "session_meta", "invalid parent header");
        let next = base(&meta);
        chain.push((header, reader, parent["end_ordinal_exclusive"].as_u64()));
        match next {
            Some(next) => parent = next.clone(),
            None => break meta["ordinal"].as_u64().unwrap_or(0),
        }
    };
    let mut line = String::new();
    for (header, mut reader, expected) in chain.into_iter().rev() {
        assert!(header.ends_with('\n'), "incomplete rollout header");
        visit(header.trim_end());
        ordinal += 1;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            assert!(line.ends_with('\n'), "rollout cutoff splits a row");
            visit(line.trim_end());
            ordinal += 1;
        }
        assert_eq!(reader.get_ref().limit(), 0, "short parent rollout");
        if let Some(expected) = expected {
            assert_eq!(ordinal, expected, "wrong inherited rollout length");
        }
    }
    Ok(())
}
