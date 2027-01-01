//! `delta tui send`: send a message to a session of an agent in the setting `agent`, as delta tui
//! does, for other programs.

use super::{
    acp::{self, Session},
    messages::AgentEvent,
};
use crate::{Res, error::Error};
use serde_json::json;
use std::{collections::BTreeMap, io::Write, path::Path};

/// Send `message` to the session `session` of `agent`, one of `agents`, by name with their commands,
/// or to a new one, started in `dir`, and print what comes of it as it does, a JSON object a line.
/// Returns whether it was answered.
pub(crate) fn run(
    agents: &BTreeMap<String, String>,
    agent: &str,
    session: Option<String>,
    dir: &Path,
    message: String,
    out: &mut dyn Write,
) -> Res<bool> {
    let Some(command) = agents.get(agent) else {
        return Err(Error::Threads(format!(
            "Couldn't ask {agent}: it isn't an agent in delta's config"
        )));
    };
    let started = acp::start(acp::Turn {
        name: agent.to_owned(),
        command: command.clone(),
        dir: dir.to_owned(),
        session: session.map_or(Session::New, Session::Chosen),
        prompt: message,
    })
    .map_err(Error::Threads)?;
    let mut answered = false;
    for event in &started.events {
        let line = match event {
            AgentEvent::Session(id) => json!({"type": "session", "session": id}),
            AgentEvent::Waiting => json!({"type": "waiting"}),
            AgentEvent::Progress(body) => json!({"type": "progress", "body": body}),
            AgentEvent::Reply(body) => {
                answered = true;
                json!({"type": "reply", "body": body})
            }
            AgentEvent::Exited { failed: Some(why) } => json!({"type": "failed", "body": why}),
            AgentEvent::Exited { failed: None } => break,
        };
        if let Err(e) = writeln!(out, "{line}").and_then(|()| out.flush()) {
            // No one is waiting for the answer.
            started.cancel();
            return Err(Error::Term(e));
        }
    }
    Ok(answered)
}
