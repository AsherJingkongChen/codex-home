//! Synthetic rollouts. Each test has its own sessions tree, including the cards.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::updated_card;

struct Store(PathBuf);

impl Store {
    fn new() -> Self {
        let pid = std::process::id();
        let thread = std::thread::current().id();
        let root = std::env::temp_dir().join(format!("codex-home-{pid}-{thread:?}"));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn rollout(&self, day: u8, id: &str) -> PathBuf {
        let dir = self.0.join(format!("sessions/2026/01/{day:02}"));
        fs::create_dir_all(&dir).unwrap();
        dir.join(format!("rollout-2026-01-{day:02}T00-00-00-{id}.jsonl"))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn append(path: &Path, bytes: &[u8]) {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
}

const FIRST: &str = r#"{"timestamp":"2026-01-01T00:00:00Z","type":"session_meta","payload":{"id":"root","session_id":"root"}}
"#;
const DONE: &str = r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"ok"}}
"#;
const ABORT: &str = r#"{"type":"event_msg","payload":{"type":"turn_aborted"}}
"#;
const COMPACT: &str = r#"{"type":"compacted"}
{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":null}}
"#;

fn resume(parent: &str, prefix: &str, ordinal: usize) -> String {
    let meta = json!({
        "type": "session_meta", "timestamp": "2026-01-02T00:00:00Z",
        "payload": { "id": "root", "session_id": "root", "history_base": {
            "thread_id": parent, "end_byte_offset": prefix.len(), "end_ordinal_exclusive": ordinal
        }}
    });
    format!("{meta}\n")
}

#[test]
fn resume_inherits_prefixes_not_the_current_parent_cards() {
    let store = Store::new();
    let a = store.rollout(1, "root");
    let b = store.rollout(1, "root_b");
    let c = store.rollout(2, "root_c");
    let first = FIRST.to_owned() + DONE;
    fs::write(&a, first.clone() + ABORT).unwrap();
    assert_eq!(updated_card(&a)["turns"], 2);

    let middle = resume("root", &first, 2)
        + COMPACT
        + r#"{"timestamp":"2026-01-01T23:59:00Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":42}}}}
"# + DONE;
    fs::write(&b, middle.clone() + ABORT + COMPACT).unwrap();
    let parent = updated_card(&b);
    assert_eq!(parent["turns"], 3);
    assert_eq!(parent["compactions"], 2);

    // Ordinals span the chain, but the byte cutoff and hot offset are local.
    let header = resume("b", &middle, 2 + middle.lines().count());
    fs::write(&c, &header).unwrap();
    let card = updated_card(&c);
    assert_eq!(card["offset"], header.len());
    assert_eq!(card["started"], "2026-01-01T00:00:00Z");
    assert_eq!(card["turns"], 2);
    assert_eq!(card["compactions"], 1);
    assert_eq!(card["context_tokens"], 42);
    assert_eq!(card["last_reply"], "2026-01-01T23:59:00Z");
    assert!(
        card["last_message_stats"]
            .as_str()
            .unwrap()
            .contains("2 bytes")
    );
    assert_eq!(updated_card(&b), parent);
    append(&c, DONE.as_bytes());
    assert_eq!(updated_card(&c)["turns"], 3);
}

#[test]
fn fork_skips_the_inline_copy_even_across_reads() {
    let store = Store::new();
    let root = store.rollout(1, "root");
    let fork = store.rollout(1, "fork");
    fs::write(&root, FIRST.to_owned() + COMPACT + DONE).unwrap();
    let parent = updated_card(&root);
    let meta = json!({
        "timestamp":"2026-01-01T11:00:00Z", "type":"session_meta",
        "payload":{"id":"fork","session_id":"root","subagent_history_start_ordinal":5}
    });
    let nested = resume("missing", FIRST, 1);
    fs::write(&fork, format!("{meta}\n{nested}{COMPACT}")).unwrap();
    let partial = updated_card(&fork);
    assert_eq!(partial["started"], "2026-01-01T11:00:00Z");
    assert_eq!(updated_card(&root), parent);
    append(&fork, format!("{ABORT}{DONE}").as_bytes());
    let child = updated_card(&fork);
    assert_eq!(child["turns"], 1);
    assert_eq!(child["compactions"].as_u64().unwrap_or(0), 0);
    assert_eq!(updated_card(&root), parent);
    assert_eq!(updated_card(&fork), child);
}

#[test]
fn legacy_rollout_waits_for_a_complete_utf8_row() {
    let store = Store::new();
    let path = store.rollout(1, "root");
    fs::write(&path, FIRST.to_owned() + COMPACT + ABORT).unwrap();
    let before = updated_card(&path);
    assert_eq!(before["turns"], 1);
    assert_eq!(before["compactions"], 1);
    assert!(before["last_message_stats"].is_null());
    let row = DONE.replace("ok", "雪");
    let (left, right) = row.as_bytes().split_at(row.find('雪').unwrap() + 1);
    append(&path, left);
    assert_eq!(updated_card(&path), before);
    append(&path, right);
    let after = updated_card(&path);
    assert_eq!(after["turns"], 2);
    assert_eq!(updated_card(&path), after);
}

#[test]
fn archived_parent_cutoff_is_in_uncompressed_bytes() {
    let store = Store::new();
    let path = store.rollout(2, "root_b");
    let archive = store.0.join("archived_sessions");
    fs::create_dir(&archive).unwrap();
    let compressed = archive.join("rollout-2026-01-01T00-00-00-root.jsonl.zst");
    let prefix = FIRST.to_owned() + COMPACT + DONE;
    let full = format!("{prefix}{ABORT}");
    fs::write(compressed, zstd::encode_all(full.as_bytes(), 1).unwrap()).unwrap();
    fs::write(&path, resume("root", &prefix, 4)).unwrap();
    let card = updated_card(&path);
    assert_eq!(card["turns"], 1);
    assert_eq!(card["compactions"], 1);
}

#[test]
fn attached_history_stops_at_the_fork_even_after_a_revert() {
    let store = Store::new();
    let child = store.rollout(1, "child");
    let resumed = store.rollout(2, "child_new");
    let mut header: serde_json::Value =
        serde_json::from_str(&resume("outside", FIRST, 50)).unwrap();
    header["ordinal"] = json!(50);
    header["payload"]["id"] = json!("child");
    header["payload"]["attached_thread"] = json!(true);
    header["payload"]["forked_from_ordinal_exclusive"] = json!(50);
    let prefix = format!("{header}\n{DONE}");
    fs::write(&child, &prefix).unwrap();
    fs::write(&resumed, resume("child", &prefix, 52) + ABORT).unwrap();
    assert_eq!(updated_card(&resumed)["turns"], 2);
}

#[test]
fn an_incomplete_prefix_cannot_poison_the_child_card() {
    let store = Store::new();
    let parent = store.rollout(1, "root");
    let child = store.rollout(2, "root_new");
    let prefix = FIRST.to_owned() + DONE;
    fs::write(&parent, FIRST).unwrap();
    fs::write(&child, resume("root", &prefix, 2)).unwrap();
    assert!(std::panic::catch_unwind(|| updated_card(&child)).is_err());
    append(&parent, DONE.as_bytes());
    assert_eq!(updated_card(&child)["turns"], 1);
    // A warm card never needs to re-open the ancestor.
    fs::remove_file(parent).unwrap();
    append(&child, ABORT.as_bytes());
    assert_eq!(updated_card(&child)["turns"], 2);
}
