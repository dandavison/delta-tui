//! Agents delta tui starts, over the Agent Client Protocol (<https://agentclientprotocol.com>),
//! version 1: JSON-RPC, a message a line, on the stdin and stdout of a command in the user's
//! config. An agent is started for one turn, which answers one message, and exits after it; its
//! session, which the agent keeps, is continued by the next turn.

use super::messages::{AgentEvent, StartedAgent};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{File, TryLockError},
    io::{BufRead, BufReader, Lines, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};

/// What a comment's session starts with if delta tui sent the agent the message, so that it is not
/// taken for one the agent gave, as by `--agent-session`.
const PREFIX: &str = "acp:";

/// What it can start with instead, in a comment an earlier delta wrote, if the session was open in
/// another program.
const OPEN_PREFIX: &str = "live:";

/// What it starts with if delta found that the agent that wrote it runs in the session, which sends
/// no message there: the agent listens for them.
const FOUND_PREFIX: &str = "in:";

/// A session as a comment records it.
pub(crate) fn recorded(session: &str) -> String {
    format!("{PREFIX}{session}")
}

/// The session `session` as a comment records it, or a listener, for an agent found to run in it.
pub(crate) fn recorded_found(session: &str) -> String {
    format!("{FOUND_PREFIX}{session}")
}

/// The id of the session `recorded`, if it is one an agent knows rather than what the agent said of
/// where it runs.
pub(crate) fn id_recorded(recorded: &str) -> Option<&str> {
    [PREFIX, OPEN_PREFIX, FOUND_PREFIX]
        .iter()
        .find_map(|prefix| recorded.strip_prefix(prefix))
}

/// The session an agent answers in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Session {
    New,
    /// A session the person chose, which has not seen the thread.
    Chosen(String),
    /// The thread's session, which the agent has answered in before.
    Continued(String),
}

impl Session {
    /// The session the next message in a thread goes on with, as the last comment in it by the
    /// agent records it: none if delta tui knows no way to.
    pub fn of_comment(recorded: &str) -> Option<Self> {
        [PREFIX, OPEN_PREFIX]
            .iter()
            .find_map(|prefix| recorded.strip_prefix(prefix))
            .map(|id| Self::Continued(id.to_owned()))
    }

    /// Its id, if it is not yet to be made.
    fn id(&self) -> Option<&str> {
        match self {
            Self::New => None,
            Self::Chosen(id) | Self::Continued(id) => Some(id),
        }
    }

    /// The session as comments record it, once it is known.
    pub fn recorded(&self) -> Option<String> {
        self.id().map(recorded)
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
pub(crate) fn start(turn: Turn) -> Result<StartedAgent, String> {
    let mut agent = Agent::start(&turn.command, &turn.dir)
        .map_err(|e| format!("Couldn't ask {}: {e}", turn.name))?;
    let pid = agent.child.id();
    let (events, received) = std::sync::mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let is_cancelled = Arc::clone(&cancelled);
    // Taken now, as agents can be ready in another order than they are started in.
    let mut held = Held {
        place: turn.session.id().map(Place::take),
        file: None,
    };
    std::thread::spawn(move || {
        let name = turn.name.clone();
        let ended = agent
            .client
            .take_turn(turn, &events, &is_cancelled, &mut held);
        let failed = agent
            .finish(ended)
            .err()
            .map(|why| format!("Couldn't ask {name}: {why}"));
        // The session is free once the agent has exited.
        drop(held);
        let _ = events.send(AgentEvent::Exited { failed });
    });
    Ok(StartedAgent {
        pid,
        cancelled,
        events: received,
    })
}

/// A session an agent says it has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Listed {
    pub id: String,
    pub title: String,
    /// The directory it was started in.
    pub dir: String,
    pub updated: Option<chrono::DateTime<chrono::FixedOffset>>,
    /// Whether another program has it open, as far as the agent knows.
    pub open: bool,
}

impl Listed {
    /// Its title in a line, or the start of its id if it has none.
    pub fn short_title(&self) -> String {
        let title: Vec<&str> = self.title.split_whitespace().collect();
        match title[..] {
            [] => self.id.chars().take(8).collect(),
            _ => title.join(" "),
        }
    }

    /// The directory it was started in, from the home directory.
    pub fn short_dir(&self) -> String {
        let home = etcetera::home_dir().unwrap_or_default();
        match Path::new(&self.dir).strip_prefix(home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => self.dir.clone(),
        }
    }
}

/// `dir`, cut to `width` from its start, as its end tells it from others.
pub(crate) fn cut_dir(dir: &str, width: usize) -> String {
    let length = dir.chars().count();
    if length <= width {
        return dir.to_owned();
    }
    let end: String = dir.chars().skip(length - width.saturating_sub(1)).collect();
    format!("…{end}")
}

/// `text`, cut to `width`.
pub(crate) fn cut(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let start: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{start}…")
}

/// How many times an agent is asked for more of its sessions: it gives the latest first.
const PAGES: usize = 8;

/// The sessions of the agent that `command` runs, or why they can't be listed. None if it can't
/// list them.
pub(crate) fn sessions(command: &str, dir: &Path) -> Result<Vec<Listed>, String> {
    let mut agent = Agent::start(command, dir).map_err(|e| e.to_string())?;
    match agent.client.list() {
        Ok(listed) => {
            // Some take seconds to exit once their stdin closes, and nothing is lost here.
            crate::diff_renderer::kill(agent.child);
            Ok(listed)
        }
        failed => agent.finish(failed),
    }
}

/// An agent's ACP command, running.
struct Agent {
    child: Child,
    client: Client,
    stderr: std::thread::JoinHandle<String>,
}

impl Agent {
    fn start(command: &str, dir: &Path) -> std::io::Result<Self> {
        let mut shell = Command::new("sh");
        shell
            .arg("-c")
            .arg(command)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A group of its own, for `ctrl+c` to stop with what it runs. If delta tui dies, the
        // agent's stdin closes, at which it exits.
        crate::diff_renderer::in_own_group(&mut shell);
        let mut child = shell.spawn()?;
        let client = Client {
            stdin: child.stdin.take().expect("stdin is piped"),
            lines: BufReader::new(child.stdout.take().expect("stdout is piped")).lines(),
            last_id: 0,
            refused: vec![],
        };
        let mut stderr = child.stderr.take().expect("stderr is piped");
        Ok(Self {
            child,
            client,
            stderr: std::thread::spawn(move || {
                let mut text = vec![];
                let _ = stderr.read_to_end(&mut text);
                String::from_utf8_lossy(&text).into_owned()
            }),
        })
    }

    /// What it was to do, once it has `ended`, or why it couldn't, once it has exited.
    fn finish<T>(self, ended: Result<T, Failure>) -> Result<T, String> {
        drop(self.client);
        let status = wait(self.child);
        ended.map_err(|failure| match failure {
            Failure::Said(why) | Failure::SaidWithAction(why) => why,
            Failure::Exited => {
                // Its last line, as adapters log to stderr too.
                let stderr = self.stderr.join().unwrap_or_default();
                let said = stderr.trim().lines().next_back().unwrap_or_default();
                match said.strip_prefix("Error: ").unwrap_or(said) {
                    "" => match status {
                        Some(status) => format!("it exited without answering ({status})"),
                        None => "it stopped answering".to_owned(),
                    },
                    said => said.to_owned(),
                }
            }
        })
    }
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

/// For each session, the messages this delta tui has for it that are not answered yet, in the order
/// they were sent.
static QUEUES: Mutex<BTreeMap<String, VecDeque<u64>>> = Mutex::new(BTreeMap::new());

/// A message's place in the queue for its session, which it leaves when dropped.
struct Place {
    session: String,
    number: u64,
}

impl Place {
    fn take(session: &str) -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let number = LAST.fetch_add(1, Ordering::SeqCst);
        let mut queues = QUEUES.lock().unwrap();
        let queue = queues.entry(session.to_owned()).or_default();
        queue.push_back(number);
        Self {
            session: session.to_owned(),
            number,
        }
    }

    fn is_first(&self) -> bool {
        let queues = QUEUES.lock().unwrap();
        queues[&self.session].front() == Some(&self.number)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut queues = QUEUES.lock().unwrap();
        if let Some(queue) = queues.get_mut(&self.session) {
            queue.retain(|number| *number != self.number);
            if queue.is_empty() {
                queues.remove(&self.session);
            }
        }
    }
}

/// What keeps other messages from a session while one is answered in it.
struct Held {
    /// Against those of this delta tui.
    place: Option<Place>,
    /// Against those of any other, by a lock on it.
    file: Option<File>,
}

/// Wait until no message to the session `id` is being answered by an agent any delta tui started, nor,
/// with a `place` in its queue, waiting before it, and keep others waiting while what this gives is
/// held: what a session is told by two processes at once is lost.
fn hold(
    id: &str,
    place: Option<&Place>,
    cancelled: &AtomicBool,
    events: &Sender<AgentEvent>,
) -> Result<File, Failure> {
    let name: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let path = std::env::temp_dir().join(format!("delta-session-{name}.lock"));
    let failed =
        |e: std::io::Error| Failure::Said(format!("it couldn't lock {}: {e}", path.display()));
    let file = File::create(&path).map_err(failed)?;
    let mut told = false;
    loop {
        let tried = match place.is_none_or(Place::is_first) {
            true => file.try_lock(),
            false => Err(TryLockError::WouldBlock),
        };
        match tried {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if cancelled.load(Ordering::SeqCst) => {
                return Err(Failure::Exited);
            }
            Err(TryLockError::WouldBlock) => {
                if !std::mem::replace(&mut told, true) {
                    let _ = events.send(AgentEvent::Waiting);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(TryLockError::Error(e)) => return Err(failed(e)),
        }
    }
}

/// Why an agent didn't do what it was to.
enum Failure {
    /// The agent closed its stdout, as when it exits.
    Exited,
    /// What went wrong.
    Said(String),
    /// What went wrong and what to do, from `delta tui acp`.
    SaidWithAction(String),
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
    /// Say hello, giving what the agent can do.
    fn initialize(&mut self) -> Result<Value, Failure> {
        let mut agent = self.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {"name": "delta tui", "version": env!("CARGO_PKG_VERSION")},
            }),
            &mut |_| {},
        )?;
        if agent["protocolVersion"] != 1 {
            return Err(Failure::Said(format!(
                "it speaks version {} of the Agent Client Protocol, and delta version 1",
                agent["protocolVersion"]
            )));
        }
        Ok(agent["agentCapabilities"].take())
    }

    /// The agent's sessions, the latest first: none if it can't list them.
    fn list(&mut self) -> Result<Vec<Listed>, Failure> {
        let mut listed = vec![];
        if self.initialize()?["sessionCapabilities"]["list"].is_null() {
            return Ok(listed);
        }
        let mut params = json!({});
        for _ in 0..PAGES {
            let page = self.request("session/list", params, &mut |_| {})?;
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            let sessions = page["sessions"].as_array().into_iter().flatten();
            listed.extend(sessions.map(|session| {
                Listed {
                    id: text(&session["sessionId"]),
                    title: text(&session["title"]),
                    dir: text(&session["cwd"]),
                    updated: session["updatedAt"]
                        .as_str()
                        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()),
                    open: session["_meta"][crate::open_session::OPEN] == true,
                }
            }));
            let Some(more) = page["nextCursor"].as_str() else {
                break;
            };
            params = json!({"cursor": more});
        }
        Ok(listed)
    }

    /// Give the agent the message of `turn`, sending on what it says as `events`. The session is
    /// `held` against other messages to it for as long as the agent has it, which is not at all if it
    /// is open in another program, which takes messages when it can.
    fn take_turn(
        &mut self,
        turn: Turn,
        events: &Sender<AgentEvent>,
        cancelled: &AtomicBool,
        held: &mut Held,
    ) -> Result<(), Failure> {
        let ignore = &mut |_: &Value| {};
        let capabilities = self.initialize()?;
        let can = |what: &str| !capabilities["sessionCapabilities"][what].is_null();
        let place = |session: Option<&str>| {
            let mut params = json!({"cwd": turn.dir, "mcpServers": []});
            if let Some(session) = session {
                params["sessionId"] = session.into();
            }
            params
        };
        let mut open = false;
        let session = match &turn.session {
            Session::New => id_of(&self.request("session/new", place(None), ignore)?)?,
            Session::Chosen(id) | Session::Continued(id) => {
                let instead = match turn.session {
                    Session::Chosen(_) => "Choose another session",
                    _ => "Start a new thread",
                };
                let method = if can("resume") {
                    "session/resume"
                } else if capabilities["loadSession"] == true {
                    // Sends the session's history first, which is ignored.
                    "session/load"
                } else {
                    let instead = match turn.session {
                        Session::Chosen(_) => "Choose a new session",
                        _ => instead,
                    };
                    return Err(Failure::Said(format!(
                        "it can't continue sessions. {instead}"
                    )));
                };
                held.file = Some(hold(id, held.place.as_ref(), cancelled, events)?);
                let resumed = self
                    .request(method, place(Some(id)), ignore)
                    .map_err(|e| e.or(instead))?;
                open = resumed["_meta"][crate::open_session::OPEN] == true;
                if open {
                    *held = Held {
                        place: None,
                        file: None,
                    };
                }
                id.clone()
            }
        };
        if turn.session == Session::New {
            held.file = Some(hold(&session, None, cancelled, events)?);
        }
        let _ = events.send(AgentEvent::Session(session.clone()));
        let prompt = match open {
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
                let _ = events.send(AgentEvent::Progress(body.clone()));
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
        let _ = events.send(AgentEvent::Reply(body));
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
                    let why = error_text(&message["error"]);
                    return Err(
                        match message["error"]["data"][crate::open_session::OPEN] == true {
                            true => Failure::SaidWithAction(why),
                            false => Failure::Said(why),
                        },
                    );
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
    /// The failure, with what to do `instead`, unless it says what to do itself.
    fn or(self, instead: &str) -> Self {
        match self {
            Failure::Said(why) => {
                Failure::Said(format!("{}. {instead}", why.trim_end_matches('.')))
            }
            Failure::SaidWithAction(_) | Failure::Exited => self,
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
