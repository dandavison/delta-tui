//! Codex's sessions, which it calls threads: a lock file the process that writes one holds, and
//! transcripts. It has a command that queues a message for a session, which the program that has it
//! open takes once its turn has ended.

use super::agent::{Doing, Entry, Process, Sessions, WayIn, directory, held};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Codex {
    /// Its home directory.
    dir: PathBuf,
}

impl Codex {
    pub(super) fn from_env() -> Result<Self, String> {
        let dir = directory(Some("CODEX_HOME"), ".codex")?;
        Ok(Self { dir })
    }
}

impl Sessions for Codex {
    fn open(&self) -> HashMap<String, Process> {
        held(&self.dir.join("thread-writer-locks"), "lock")
    }

    fn way_in(&self, id: &str, _: &Process) -> Option<WayIn> {
        let queue = ["codex", "queue", "--thread", id];
        Some(WayIn::Command(
            queue.map(str::to_owned).to_vec(),
            "--message",
        ))
    }

    /// It keeps no word of it, and none is needed: it takes what is queued when it can.
    fn doing(&self, _: &str, _: &Process) -> Doing {
        Doing::Working
    }

    /// In a directory for the day the session was started.
    fn transcript(&self, id: &str) -> Option<PathBuf> {
        let end = format!("-{id}.jsonl");
        let within = |dir: &Path| {
            let mut paths: Vec<PathBuf> = fs::read_dir(dir)
                .into_iter()
                .flatten()
                .filter_map(|entry| Some(entry.ok()?.path()))
                .collect();
            // The latest first.
            paths.sort_by(|a, b| b.cmp(a));
            paths.into_iter()
        };
        within(&self.dir.join("sessions"))
            .flat_map(|year| within(&year))
            .flat_map(|month| within(&month))
            .flat_map(|day| within(&day))
            .find(|path| path.to_string_lossy().ends_with(&end))
    }

    fn entries(&self, record: &Value) -> Vec<Entry> {
        entries(record)
    }
}

/// What was said and done in `record`.
fn entries(record: &Value) -> Vec<Entry> {
    if record["type"] != "event_msg" {
        return vec![];
    }
    let event = &record["payload"];
    let entry = match event["type"].as_str() {
        Some("task_complete") => Some(Entry::Ended),
        Some("turn_aborted") => Some(Entry::Stopped),
        Some("item_completed") => {
            let item = &event["item"];
            let id = item["id"].as_str().unwrap_or_default().to_owned();
            let text = || {
                let parts = item["content"].as_array().into_iter().flatten();
                let texts: Vec<&str> = parts.filter_map(|part| part["text"].as_str()).collect();
                texts.join("\n")
            };
            match item["type"].as_str() {
                Some("UserMessage") => Some(Entry::Asked(text())),
                Some("AgentMessage") => Some(Entry::Said { id, text: text() }),
                Some("CommandExecution") => {
                    let words = item["command"].as_array().into_iter().flatten();
                    // Of a shell's, the last is what it runs.
                    let command = words.last().and_then(Value::as_str).unwrap_or("a command");
                    let line = command.lines().next().unwrap_or_default();
                    Some(Entry::Tool {
                        id,
                        title: format!("Ran {line}"),
                    })
                }
                _ => None,
            }
        }
        _ => None,
    };
    entry.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_transcript_says_what_each_said_and_did() {
        let item = |item: Value| {
            entries(&json!({"type": "event_msg",
                "payload": {"type": "item_completed", "item": item}}))
        };
        assert_eq!(
            item(json!({"type": "UserMessage", "id": "u",
                "content": [{"type": "text", "text": "Is it right?"}]})),
            [Entry::Asked("Is it right?".into())]
        );
        assert_eq!(
            item(json!({"type": "CommandExecution", "id": "c",
                "command": ["/bin/zsh", "-lc", "ls\nls"]})),
            [Entry::Tool {
                id: "c".into(),
                title: "Ran ls".into()
            }]
        );
        assert_eq!(
            item(json!({"type": "AgentMessage", "id": "a",
                "content": [{"type": "Text", "text": "Yes."}]})),
            [Entry::Said {
                id: "a".into(),
                text: "Yes.".into()
            }]
        );
        assert_eq!(item(json!({"type": "Reasoning", "id": "r"})), []);
        for (event, entry) in [
            ("task_complete", Entry::Ended),
            ("turn_aborted", Entry::Stopped),
        ] {
            let record = json!({"type": "event_msg", "payload": {"type": event}});
            assert_eq!(entries(&record), [entry]);
        }
        let other = json!({"type": "response_item", "payload": {"type": "message"}});
        assert_eq!(entries(&other), []);
    }

    #[test]
    fn a_transcript_is_found_by_its_sessions_id() {
        let dir = temp_dir::TempDir::new().unwrap();
        let day = dir.path().join("sessions/2026/12/31");
        fs::create_dir_all(&day).unwrap();
        let path = day.join("rollout-2026-12-31T15-02-53-01a2-b.jsonl");
        fs::write(&path, "").unwrap();
        let codex = Codex {
            dir: dir.path().to_owned(),
        };
        assert_eq!(codex.transcript("01a2-b"), Some(path));
        assert_eq!(codex.transcript("01a2-c"), None);
    }
}
