//! Antigravity CLI's sessions, which it calls conversations: a lock file its process holds for each
//! it has open, a database of what each is doing, and transcripts.

use super::{
    agent::{Doing, Entry, Process, Sessions, WayIn, directory, held, title},
    terminal::Pane,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{collections::HashMap, path::PathBuf, time::Duration};

pub(super) struct Antigravity {
    /// Its data directory.
    dir: PathBuf,
}

impl Antigravity {
    pub(super) fn from_env() -> Result<Self, String> {
        let dir = directory(None, ".gemini/antigravity-cli")?;
        Ok(Self { dir })
    }

    /// A conversation's status, and whether it waits for the person.
    fn status(&self, id: &str) -> rusqlite::Result<(String, bool)> {
        let db = Connection::open_with_flags(
            self.dir.join("conversation_summaries.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        db.busy_timeout(Duration::from_secs(1))?;
        db.query_row(
            "SELECT status, has_waiting_steps FROM conversation_summaries \
             WHERE conversation_id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }
}

impl Sessions for Antigravity {
    fn open(&self) -> HashMap<String, Process> {
        held(&self.dir.join("presence"), "lock")
    }

    fn way_in(&self, _: &str, process: &Process) -> Option<WayIn> {
        Pane::of(process.pid).map(WayIn::Typed)
    }

    fn doing(&self, id: &str, _: &Process) -> Doing {
        match self.status(id) {
            Ok((_, true)) => Doing::Waiting("an answer".to_owned()),
            Ok((status, _)) if status == "CASCADE_RUN_STATUS_RUNNING" => Doing::Working,
            // It is in the database once something has been said in it.
            _ => Doing::Nothing,
        }
    }

    fn transcript(&self, id: &str) -> Option<PathBuf> {
        let conversation = self.dir.join("brain").join(id);
        let path = conversation.join(".system_generated/logs/transcript.jsonl");
        path.is_file().then_some(path)
    }

    fn entries(&self, record: &Value) -> Vec<Entry> {
        entries(record)
    }
}

/// What was said and done in `record`. A turn's last step is one in which the agent calls no tool.
fn entries(record: &Value) -> Vec<Entry> {
    let content = record["content"].as_str().unwrap_or_default().trim();
    let step = record["step_index"].to_string();
    match record["type"].as_str() {
        Some("USER_INPUT") => {
            let asked = content
                .split_once("<USER_REQUEST>")
                .and_then(|(_, rest)| rest.split_once("</USER_REQUEST>"))
                .map_or(content, |(asked, _)| asked);
            vec![Entry::Asked(asked.trim().to_owned())]
        }
        Some("PLANNER_RESPONSE") if record["status"] == "DONE" => {
            let said = (!content.is_empty()).then(|| Entry::Said {
                id: step.clone(),
                text: content.to_owned(),
            });
            let calls = record["tool_calls"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            let tools = calls.iter().enumerate().map(|(i, call)| Entry::Tool {
                id: format!("{step}-{i}"),
                title: title(
                    call["name"].as_str().unwrap_or("Using a tool"),
                    &call["args"],
                ),
            });
            let ended = calls.is_empty().then_some(Entry::Ended);
            said.into_iter().chain(tools).chain(ended).collect()
        }
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_transcript_says_what_each_said_and_did() {
        let said = |text: &str| Entry::Said {
            id: "3".into(),
            text: text.into(),
        };
        let step = |more: Value| {
            let mut record = json!({"step_index": 3, "status": "DONE"});
            record
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            entries(&record)
        };
        assert_eq!(
            step(json!({"type": "USER_INPUT", "content":
                "<USER_REQUEST>\nIs it right?\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"})),
            [Entry::Asked("Is it right?".into())]
        );
        assert_eq!(
            step(
                json!({"type": "PLANNER_RESPONSE", "content": "I'll look.", "tool_calls":
                [{"name": "run_command", "args": {"CommandLine": "\"ls\"", "toolSummary": "\"List\""}}]})
            ),
            [
                said("I'll look."),
                Entry::Tool {
                    id: "3-0".into(),
                    title: "run_command: List".into()
                }
            ]
        );
        assert_eq!(
            step(json!({"type": "PLANNER_RESPONSE", "content": "Yes."})),
            [said("Yes."), Entry::Ended]
        );
        assert_eq!(step(json!({"type": "GENERIC", "content": "output"})), []);
        assert_eq!(step(json!({"type": "SYSTEM_MESSAGE", "content": "x"})), []);
    }
}
