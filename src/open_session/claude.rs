//! Claude Code's sessions: which are open, what each is doing, and what is said in them, as Claude
//! Code records them in its config directory. It documents none of this.

use super::{Place, terminal::Pane};
use serde::Deserialize;
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub(super) struct Claude {
    /// Its config directory.
    dir: PathBuf,
}

/// A process with a session open, as the file it keeps in `sessions` says.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Running {
    pid: u32,
    session_id: String,
    #[serde(default)]
    status: String,
    waiting_for: Option<String>,
}

/// A session open in a terminal.
pub(super) struct Open {
    pub(super) pane: Pane,
    /// The file its process keeps.
    process: PathBuf,
    session: String,
    /// Its config directory.
    dir: PathBuf,
}

/// What a session is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Doing {
    Nothing,
    Working,
    /// Waiting for the person, for this.
    Waiting(String),
}

/// Something in a session's transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    /// The person said this, in a message of its own or while the agent was working.
    Asked(String),
    /// The agent said this, in the message with this id.
    Said { id: String, text: String },
    /// The agent called a tool: its id, and what it does, in a line.
    Tool { id: String, title: String },
    /// The turn ended.
    Ended,
    /// The person stopped the turn.
    Stopped,
}

impl Claude {
    pub(super) fn from_env() -> Result<Self, String> {
        let dir = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => etcetera::home_dir()
                .map_err(|_| "Couldn't find your home directory: set HOME".to_owned())?
                .join(".claude"),
        };
        Ok(Self { dir })
    }

    /// Where the session `id` is.
    pub(super) fn place_of(&self, id: &str) -> Place {
        let Some((process, running)) = self.running(id) else {
            return Place::Nowhere;
        };
        match Pane::of(running.pid) {
            Some(pane) => Place::Terminal(Open {
                pane,
                process,
                session: id.to_owned(),
                dir: self.dir.clone(),
            }),
            None => Place::Unreachable(
                "it is open in a program that delta can't send messages to. Close it there first"
                    .to_owned(),
            ),
        }
    }

    /// The process that has the session `id` open, and its file. A file can be left by one that has
    /// gone.
    fn running(&self, id: &str) -> Option<(PathBuf, Running)> {
        fs::read_dir(self.dir.join("sessions"))
            .ok()?
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .filter_map(|path| Some((path.clone(), read(&path)?)))
            .find(|(_, running)| running.session_id == id && is_alive(running.pid))
    }
}

fn read(process: &Path) -> Option<Running> {
    serde_json::from_slice(&fs::read(process).ok()?).ok()
}

#[cfg(unix)]
fn is_alive(pid: u32) -> bool {
    // SAFETY: kill(2) with signal 0 sends nothing and touches no memory.
    let killed = unsafe { libc::kill(pid as libc::pid_t, 0) };
    killed == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Terminals that can be sent messages run only on unix.
#[cfg(not(unix))]
fn is_alive(_: u32) -> bool {
    false
}

impl Open {
    /// What it is doing, or `None` if it has been closed.
    pub(super) fn doing(&self) -> Option<Doing> {
        let running = read(&self.process)
            .filter(|running| running.session_id == self.session && is_alive(running.pid))?;
        Some(match &*running.status {
            // It has a command of its own running, in the background.
            "idle" | "shell" => Doing::Nothing,
            "waiting" => Doing::Waiting(
                running
                    .waiting_for
                    .unwrap_or_else(|| "an answer".to_owned()),
            ),
            _ => Doing::Working,
        })
    }

    /// Its id, for a name of its own.
    pub(super) fn id(&self) -> &str {
        &self.session
    }

    /// Its transcript, read from its end as it is now.
    pub(super) fn transcript(&self) -> Transcript {
        let mut transcript = Transcript {
            dir: self.dir.join("projects"),
            name: format!("{}.jsonl", self.session),
            read: 0,
        };
        if let Some(path) = transcript.path() {
            transcript.read = fs::metadata(path).map_or(0, |file| file.len());
        }
        transcript
    }
}

/// A session's transcript, a JSON object a line, read as it grows.
pub(super) struct Transcript {
    /// The directory of the directories transcripts are in, one for each directory Claude Code was
    /// started in.
    dir: PathBuf,
    name: String,
    /// How much of it has been read.
    read: u64,
}

impl Transcript {
    /// Where it is: nowhere until something is said in the session.
    fn path(&self) -> Option<PathBuf> {
        fs::read_dir(&self.dir)
            .ok()?
            .filter_map(|entry| Some(entry.ok()?.path().join(&self.name)))
            .find(|path| path.is_file())
    }

    /// What has been written since it was last read, but for a line still being written.
    pub(super) fn more(&mut self) -> Vec<Entry> {
        let mut text = vec![];
        let read = self.path().and_then(|path| {
            let mut file = File::open(path).ok()?;
            file.seek(SeekFrom::Start(self.read)).ok()?;
            file.read_to_end(&mut text).ok()
        });
        if read.is_none() {
            return vec![];
        }
        let whole = text.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        self.read += whole as u64;
        text[..whole]
            .split(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice(line).ok())
            .flat_map(|record| entries(&record))
            .collect()
    }
}

/// What the person and the agent said and did in `record`, less what agents the agent started did.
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
                .map(|text| Entry::Asked(text.to_owned()))
                .into_iter()
                .collect()
        }
        Some("user") if !record["interruptedMessageId"].is_null() => vec![Entry::Stopped],
        Some("user") if record["isMeta"] != true && record["promptSource"] != "system" => {
            match texts() {
                text if text.trim().is_empty() => vec![],
                text if text.starts_with("[Request interrupted by user") => vec![Entry::Stopped],
                text => vec![Entry::Asked(text)],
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
                    title: title(block),
                }),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

/// A tool call in a line: the tool, and the argument that says what it is for.
fn title(tool: &Value) -> String {
    let name = tool["name"].as_str().unwrap_or("Using a tool");
    let input = &tool["input"];
    let what = [
        "description",
        "file_path",
        "pattern",
        "query",
        "url",
        "command",
    ]
    .into_iter()
    .find_map(|argument| input[argument].as_str())
    .and_then(|what| what.lines().next());
    match what {
        Some(what) => format!("{name}: {what}"),
        None => name.to_owned(),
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
