//! Claude Code's sessions, in its config directory: a file for each process, which says what session
//! it has open and what it is doing, and transcripts.

use super::{
    agent::{Doing, Entry, Process, Sessions, WayIn, directory, is_alive, title},
    terminal::Pane,
};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub(super) struct Claude {
    /// Its config directory.
    dir: PathBuf,
}

/// What a process says of itself.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Running {
    pid: u32,
    session_id: String,
    #[serde(default)]
    status: String,
    waiting_for: Option<String>,
}

fn read(file: &Path) -> Option<Running> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

impl Claude {
    pub(super) fn from_env() -> Result<Self, String> {
        let dir = directory(Some("CLAUDE_CONFIG_DIR"), ".claude")?;
        Ok(Self { dir })
    }

    /// With `dir` its config directory.
    #[cfg(all(test, unix))]
    pub(super) fn at(dir: PathBuf) -> Self {
        Self { dir }
    }
}

impl Sessions for Claude {
    fn open(&self) -> HashMap<String, Process> {
        let files = fs::read_dir(self.dir.join("sessions"));
        files
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let file = entry.ok()?.path();
                // One can be left by a process that has gone.
                let running = read(&file).filter(|running| is_alive(running.pid))?;
                let pid = running.pid;
                Some((running.session_id, Process { pid, file }))
            })
            .collect()
    }

    fn way_in(&self, _: &str, process: &Process) -> Option<WayIn> {
        Pane::of(process.pid).map(WayIn::Typed)
    }

    fn doing(&self, id: &str, process: &Process) -> Doing {
        let Some(running) = read(&process.file).filter(|running| running.session_id == id) else {
            return Doing::Nothing;
        };
        match &*running.status {
            // It has a command of its own running, in the background.
            "idle" | "shell" => Doing::Nothing,
            "waiting" => {
                let what = running.waiting_for;
                Doing::Waiting(what.unwrap_or_else(|| "an answer".to_owned()))
            }
            _ => Doing::Working,
        }
    }

    /// In a directory for the one Claude Code was started in.
    fn transcript(&self, id: &str) -> Option<PathBuf> {
        let name = format!("{id}.jsonl");
        fs::read_dir(self.dir.join("projects"))
            .ok()?
            .filter_map(|entry| Some(entry.ok()?.path().join(&name)))
            .find(|path| path.is_file())
    }

    fn entries(&self, record: &Value) -> Vec<Entry> {
        entries(record)
    }
}

/// `text` as the person pasted it. Claude Code puts a long paste between `<pasted_content>` tags, on
/// lines of their own, in pieces cut anywhere.
fn without_paste_tags(text: &str) -> String {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"\n?</?pasted_content id="[^"]*">\n?"#).unwrap());
    TAG.replace_all(text, "").into_owned()
}

/// What was said and done in `record`, less what agents the agent started did.
fn entries(record: &Value) -> Vec<Entry> {
    if record["isSidechain"] == true {
        return vec![];
    }
    let content = &record["message"]["content"];
    let blocks = || content.as_array().into_iter().flatten();
    let texts = || {
        let texts: Vec<&str> = blocks()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect();
        content.as_str().map_or(texts.join("\n"), str::to_owned)
    };
    match record["type"].as_str() {
        Some("system") if record["subtype"] == "turn_duration" => vec![Entry::Ended],
        // What the person types while the agent works, as other news can also be.
        Some("attachment")
            if record["attachment"]["type"] == "queued_command"
                && record["attachment"]["origin"]["kind"] == "human" =>
        {
            let asked = record["attachment"]["prompt"].as_str();
            asked
                .map(|text| Entry::Asked(without_paste_tags(text)))
                .into_iter()
                .collect()
        }
        Some("user") if !record["interruptedMessageId"].is_null() => vec![Entry::Stopped],
        Some("user") if record["isMeta"] != true && record["promptSource"] != "system" => {
            match texts() {
                text if text.trim().is_empty() => vec![],
                text if text.starts_with("[Request interrupted by user") => vec![Entry::Stopped],
                text => vec![Entry::Asked(without_paste_tags(&text))],
            }
        }
        Some("assistant") => blocks()
            .filter_map(|block| match block["type"].as_str()? {
                "text" => Some(Entry::Said {
                    id: record["uuid"].as_str()?.to_owned(),
                    text: block["text"].as_str()?.to_owned(),
                }),
                "tool_use" => Some(Entry::Tool {
                    id: block["id"].as_str()?.to_owned(),
                    title: title(
                        block["name"].as_str().unwrap_or("Using a tool"),
                        &block["input"],
                    ),
                }),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_transcript_says_what_each_said_and_did() {
        let asked = |text: &str| vec![Entry::Asked(text.to_owned())];
        for (record, expected) in [
            (
                json!({"type": "user", "message": {"content": "Hello"}}),
                asked("Hello"),
            ),
            (
                json!({"type": "user", "message": {"content": [{"type": "text", "text": "Hi"}]}}),
                asked("Hi"),
            ),
            (
                json!({"type": "user", "message": {"content":
                    "\n<pasted_content id=\"0424\">\nIs the co\n</pasted_content id=\"0424\">\n\
                     <pasted_content id=\"0424\">\nde right?\n</pasted_content id=\"0424\">\n"}}),
                asked("Is the code right?"),
            ),
            (
                json!({"type": "attachment", "attachment": {
                    "type": "queued_command", "prompt": "And this?", "origin": {"kind": "human"}}}),
                asked("And this?"),
            ),
            (
                json!({"type": "attachment", "attachment": {"type": "queued_command",
                    "prompt": "A task ended", "origin": {"kind": "task-notification"}}}),
                vec![],
            ),
            (
                json!({"type": "assistant", "uuid": "u", "message": {"content": [
                    {"type": "thinking", "thinking": "Hm"},
                    {"type": "text", "text": "I'll look."},
                    {"type": "tool_use", "id": "t", "name": "Read", "input": {"file_path": "a.rs"}}
                ]}}),
                vec![
                    Entry::Said {
                        id: "u".into(),
                        text: "I'll look.".into(),
                    },
                    Entry::Tool {
                        id: "t".into(),
                        title: "Read: a.rs".into(),
                    },
                ],
            ),
            (
                json!({"type": "system", "subtype": "turn_duration"}),
                vec![Entry::Ended],
            ),
            (json!({"type": "system", "subtype": "away_summary"}), vec![]),
            (
                json!({"type": "user", "message": {"content": [
                    {"type": "text", "text": "[Request interrupted by user for tool use]"}]}}),
                vec![Entry::Stopped],
            ),
            (
                json!({"type": "user", "message": {"content": [{"type": "tool_result"}]}}),
                vec![],
            ),
            (
                json!({"type": "user", "isMeta": true, "message": {"content": "A skill"}}),
                vec![],
            ),
            (
                json!({"type": "user", "promptSource": "system", "message": {"content": "x"}}),
                vec![],
            ),
            (
                json!({"type": "assistant", "isSidechain": true, "uuid": "u",
                    "message": {"content": [{"type": "text", "text": "Mine"}]}}),
                vec![],
            ),
        ] {
            assert_eq!(entries(&record), expected, "{record}");
        }
    }
}
