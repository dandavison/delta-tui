//! Agents delta tui starts, over the Agent Client Protocol (<https://agentclientprotocol.com>),
//! version 1: JSON-RPC, a message a line, on the stdin and stdout of a command in the user's
//! config. An agent is started for one turn, which answers one message, and exits after it; its
//! session, which the agent keeps, is continued by the next turn. What it says is sent on as from
//! a `send-message-command` (see [`super::messages`]).

use super::messages::{MessageStreamEvent, SpawnedMessageCommand};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Lines, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, atomic::AtomicBool, mpsc::Sender},
    time::{Duration, Instant},
};

/// What a comment's session starts with if delta tui started the agent in it, so that it is not
/// taken for one the agent gave, as by `--agent-session`, which may be open in a terminal: no agent
/// keeps two processes from using a session at once, and what one of them is told is then lost.
const PREFIX: &str = "acp:";

/// What a comment's session starts with if the session is open elsewhere, and was sent the
/// message with `live-session-command`.
const LIVE_PREFIX: &str = "live:";

/// A session delta tui starts the agent in, as a comment records it.
pub(crate) fn recorded(session: &str) -> String {
    format!("{PREFIX}{session}")
}

/// The session an agent answers in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Session {
    New,
    /// A copy of a session, which is left as it is.
    CopyOf(String),
    /// A session the person chose, which has not seen the thread.
    Chosen(String),
    /// The thread's session, which delta tui has started the agent in before.
    Continued(String),
    /// A session open elsewhere, which `live-session-command` sends the message to.
    Live(String),
}

impl Session {
    /// The session the next message in a thread goes on with, as the last comment in it by the
    /// agent records it: none if delta tui knows no way to.
    pub fn of_comment(recorded: &str) -> Option<Self> {
        let started = recorded.strip_prefix(PREFIX);
        started
            .map(|id| Self::Continued(id.to_owned()))
            .or_else(|| Some(Self::Live(recorded.strip_prefix(LIVE_PREFIX)?.to_owned())))
    }

    /// The session as comments record it, once it is known: not that of a session or copy that is
    /// yet to be made.
    pub fn recorded(&self) -> Option<String> {
        match self {
            Self::New | Self::CopyOf(_) => None,
            Self::Chosen(id) | Self::Continued(id) => Some(recorded(id)),
            Self::Live(id) => Some(format!("{LIVE_PREFIX}{id}")),
        }
    }

    /// The id of the session the message is written to, if it is known: not that of a session or
    /// copy that is yet to be made.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::New | Self::CopyOf(_) => None,
            Self::Chosen(id) | Self::Continued(id) | Self::Live(id) => Some(id),
        }
    }
}

/// One turn of an agent.
pub(crate) struct Turn {
    /// The agent's name, for errors.
    pub name: String,
    /// The shell command that runs it.
    pub command: String,
    /// The directory it works in.
    pub dir: PathBuf,
    pub session: Session,
    /// What it is told, given its session's id.
    pub prompt: Box<dyn FnOnce(&str) -> String + Send>,
    /// What it is told in its place if its session is open in a terminal, which shows it as the
    /// person's own words.
    pub typed: String,
}

/// How often progress is sent on at most, as each is written to the database.
const PROGRESS_EVERY: Duration = Duration::from_millis(500);

/// How long an agent has to exit once its turn has ended, before it is killed.
const EXIT_WITHIN: Duration = Duration::from_secs(5);

/// Start `turn`.
pub(crate) fn start(turn: Turn) -> Result<SpawnedMessageCommand, String> {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(&turn.command)
        .current_dir(&turn.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A group of its own, for `ctrl+c` to stop with what it runs. If delta tui dies, the agent's
    // stdin closes, at which it exits.
    crate::diff_renderer::in_own_group(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Couldn't run {}: {e}", turn.name))?;
    let pid = child.id();
    let mut client = Client {
        stdin: child.stdin.take().expect("stdin is piped"),
        lines: BufReader::new(child.stdout.take().expect("stdout is piped")).lines(),
        last_id: 0,
        refused: vec![],
    };
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let (events, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let stderr = std::thread::spawn(move || {
            let mut text = vec![];
            let _ = stderr.read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        });
        let name = turn.name.clone();
        let ended = client.take_turn(turn, &events);
        drop(client);
        let status = wait(child);
        let failed = match ended {
            Ok(()) => None,
            Err(Failure::Said(why)) => Some(format!("Couldn't run {name}: {why}")),
            Err(Failure::Exited) => {
                // Its last line, as adapters log to stderr too.
                let stderr = stderr.join().unwrap_or_default();
                let said = stderr.trim().lines().next_back().unwrap_or_default();
                let status = status.map_or("killed".to_owned(), |status| status.to_string());
                Some(match said {
                    "" => format!("Couldn't run {name}: it exited without answering ({status})"),
                    said => format!("Couldn't run {name}: {said} ({status})"),
                })
            }
        };
        let _ = events.send(MessageStreamEvent::Exited {
            failed,
            plain_stdout: String::new(),
        });
    });
    Ok(SpawnedMessageCommand {
        pid,
        cancelled: Arc::new(AtomicBool::new(false)),
        events: received,
    })
}

/// Wait for `child` to exit, killing it if it doesn't soon.
fn wait(mut child: Child) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + EXIT_WITHIN;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    crate::diff_renderer::kill(child);
    None
}

/// Why a turn has no answer.
enum Failure {
    /// The agent closed its stdout, as when it exits.
    Exited,
    /// What went wrong.
    Said(String),
}

/// delta tui's end of the conversation with an agent.
struct Client {
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    /// The id of the last request sent.
    last_id: u64,
    /// What the agent asked permission for, all of it refused.
    refused: Vec<String>,
}

impl Client {
    fn take_turn(
        &mut self,
        turn: Turn,
        events: &Sender<MessageStreamEvent>,
    ) -> Result<(), Failure> {
        let ignore = &mut |_: &Value| {};
        let agent = self.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {"name": "delta tui", "version": env!("CARGO_PKG_VERSION")},
            }),
            ignore,
        )?;
        if agent["protocolVersion"] != 1 {
            return Err(Failure::Said(format!(
                "it speaks version {} of the Agent Client Protocol, and delta tui speaks version 1",
                agent["protocolVersion"]
            )));
        }
        let capabilities = &agent["agentCapabilities"];
        let can = |what: &str| !capabilities["sessionCapabilities"][what].is_null();
        let place = |session: Option<&str>| {
            let mut params = json!({"cwd": turn.dir, "mcpServers": []});
            if let Some(session) = session {
                params["sessionId"] = session.into();
            }
            params
        };
        let mut in_terminal = false;
        let session = match &turn.session {
            Session::Live(_) => unreachable!("live-session-command sends to it"),
            Session::New => id_of(&self.request("session/new", place(None), ignore)?)?,
            Session::CopyOf(id) => {
                if !can("fork") {
                    return Err(Failure::Said(
                        "it can't copy a session. Choose a new one".to_owned(),
                    ));
                }
                let copy = self
                    .request("session/fork", place(Some(id)), ignore)
                    .map_err(|e| e.because(&format!("it couldn't copy the session {id}")))?;
                id_of(&copy)?
            }
            Session::Chosen(id) | Session::Continued(id) => {
                let (which, instead) = match turn.session {
                    Session::Chosen(_) => (format!("the session {id}"), "Choose another"),
                    _ => ("this thread's session".to_owned(), "Start a new thread"),
                };
                let method = if can("resume") {
                    "session/resume"
                } else if capabilities["loadSession"] == true {
                    // Sends the session's history first, which is ignored.
                    "session/load"
                } else {
                    let instead = match turn.session {
                        Session::Chosen(_) => "Choose a new one",
                        _ => instead,
                    };
                    return Err(Failure::Said(format!(
                        "it can't continue a session. {instead}"
                    )));
                };
                let resumed = self
                    .request(method, place(Some(id)), ignore)
                    .map_err(|e| e.because(&format!("it couldn't continue {which}. {instead}")))?;
                in_terminal = resumed["_meta"][crate::open_session::IN_TERMINAL] == true;
                id.clone()
            }
        };
        let _ = events.send(MessageStreamEvent::Session(session.clone()));
        let prompt = match in_terminal {
            true => turn.typed,
            false => (turn.prompt)(&session),
        };
        let mut said = Said::default();
        let mut sent: Option<(Instant, String)> = None;
        let ended = self.request(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": prompt}]}),
            &mut |update| {
                said.take(update);
                if sent
                    .as_ref()
                    .is_some_and(|(at, _)| at.elapsed() < PROGRESS_EVERY)
                {
                    return;
                }
                let body = said.progress();
                if body.is_empty() || sent.as_ref().is_some_and(|(_, last)| *last == body) {
                    return;
                }
                let _ = events.send(MessageStreamEvent::Progress {
                    body: body.clone(),
                    agent: None,
                });
                sent = Some((Instant::now(), body));
            },
        )?;
        let mut notes = vec![];
        match ended["stopReason"].as_str() {
            Some("end_turn") | None => {}
            Some(reason) => notes.push(format!("(Stopped early: {reason})")),
        }
        for what in &self.refused {
            notes.push(format!("(Permission refused: {what})"));
        }
        let mut body = said.reply().to_owned();
        for note in notes {
            if !body.is_empty() {
                body += "\n\n";
            }
            body += &note;
        }
        if body.is_empty() {
            return Err(Failure::Said("it ended without an answer".to_owned()));
        }
        let _ = events.send(MessageStreamEvent::Reply { body, agent: None });
        Ok(())
    }

    fn write(&mut self, message: &Value) -> Result<(), Failure> {
        writeln!(self.stdin, "{message}")
            .and_then(|()| self.stdin.flush())
            .map_err(|_| Failure::Exited)
    }

    /// Send a request, and give its result, passing on the session's updates until it comes.
    fn request(
        &mut self,
        method: &str,
        params: Value,
        on_update: &mut dyn FnMut(&Value),
    ) -> Result<Value, Failure> {
        self.last_id += 1;
        let id = self.last_id;
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        loop {
            let Some(Ok(line)) = self.lines.next() else {
                return Err(Failure::Exited);
            };
            let Ok(mut message) = serde_json::from_str::<Value>(&line) else {
                log::info!("Not a message from an agent: {line}");
                continue;
            };
            match message["method"].as_str() {
                Some("session/update") => on_update(&message["params"]["update"]),
                Some(asked) if !message["id"].is_null() => {
                    let answer = self.answer(asked, &message);
                    self.write(&answer)?;
                }
                Some(_) => {}
                None if message["id"] == id => {
                    if message["error"].is_null() {
                        return Ok(message["result"].take());
                    }
                    return Err(Failure::Said(error_text(&message["error"])));
                }
                None => {}
            }
        }
    }

    /// The answer to a request from the agent: permission is refused, and delta tui does nothing
    /// else for it, as it said when it began.
    fn answer(&mut self, method: &str, request: &Value) -> Value {
        let id = &request["id"];
        if method != "session/request_permission" {
            return json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": format!("delta tui has no {method}")},
            });
        }
        let params = &request["params"];
        self.refused.push(
            params["toolCall"]["title"]
                .as_str()
                .unwrap_or("a tool")
                .to_owned(),
        );
        let options = params["options"].as_array().map_or(&[][..], Vec::as_slice);
        let refusal = ["reject_once", "reject_always"]
            .iter()
            .find_map(|kind| options.iter().find(|option| option["kind"] == *kind));
        let outcome = match refusal {
            Some(option) => json!({"outcome": "selected", "optionId": option["optionId"]}),
            None => json!({"outcome": "cancelled"}),
        };
        json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
    }
}

impl Failure {
    /// The failure, with what it kept delta tui from doing.
    fn because(self, what: &str) -> Self {
        match self {
            Failure::Said(why) => Failure::Said(format!("{what} ({why})")),
            Failure::Exited => self,
        }
    }
}

fn id_of(started: &Value) -> Result<String, Failure> {
    started["sessionId"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| Failure::Said("it gave no session id".to_owned()))
}

/// What a JSON-RPC error says, with its details, which some agents put the reason in.
fn error_text(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("unknown error");
    match error["data"]["details"].as_str() {
        Some(details) => format!("{message}: {details}"),
        None => message.to_owned(),
    }
}

/// What an agent has said in a turn, as messages with tool calls between them.
#[derive(Default)]
struct Said {
    /// The message being written, or the last one.
    message: String,
    /// The agent's id for it, if it gives them.
    id: Option<String>,
    /// The tool called since, which ends the message.
    tool: Option<String>,
}

impl Said {
    fn take(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                let Some(text) = update["content"]["text"].as_str() else {
                    return;
                };
                let id = update["messageId"].as_str().map(str::to_owned);
                if self.tool.take().is_some() {
                    self.message.clear();
                } else if !self.message.is_empty() && id != self.id {
                    self.message += "\n\n";
                }
                self.id = id;
                self.message += text;
            }
            Some("tool_call") => {
                self.tool = Some(
                    update["title"]
                        .as_str()
                        .unwrap_or("Using a tool")
                        .to_owned(),
                );
            }
            Some("tool_call_update") => {
                if let (Some(tool), Some(title)) = (&mut self.tool, update["title"].as_str()) {
                    *tool = title.to_owned();
                }
            }
            _ => {}
        }
    }

    /// What it is saying and doing.
    fn progress(&self) -> String {
        [Some(self.message.trim()), self.tool.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Its answer: its last message.
    fn reply(&self) -> &str {
        self.message.trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(updates: &[Value]) -> Said {
        let mut said = Said::default();
        for update in updates {
            said.take(update);
        }
        said
    }

    fn text(id: &str, text: &str) -> Value {
        json!({
            "sessionUpdate": "agent_message_chunk", "messageId": id,
            "content": {"type": "text", "text": text},
        })
    }

    #[test]
    fn the_reply_is_what_is_said_after_the_last_tool_call() {
        let tool = json!({"sessionUpdate": "tool_call", "title": "Read a.rs"});
        let updates = [
            text("1", "I'll look."),
            tool,
            text("2", "It "),
            text("2", "is."),
        ];
        assert_eq!(said(&updates[..2]).progress(), "I'll look.\n\nRead a.rs");
        assert_eq!(said(&updates).reply(), "It is.");
    }

    #[test]
    fn a_turn_ending_with_a_tool_call_replies_with_what_was_said_before_it() {
        let tool = json!({"sessionUpdate": "tool_call", "title": "Edit a.rs"});
        assert_eq!(said(&[text("1", "Fixed."), tool]).reply(), "Fixed.");
    }

    #[test]
    fn messages_with_no_tool_call_between_them_are_paragraphs() {
        assert_eq!(
            said(&[text("1", "One."), text("2", "Two.")]).reply(),
            "One.\n\nTwo."
        );
    }
}
