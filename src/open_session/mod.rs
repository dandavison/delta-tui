//! `delta tui acp <agent>`: an agent that speaks the Agent Client Protocol (ACP), which answers in a
//! session where it is. A session that is open in a terminal is sent the message there, and the
//! answer is read from its transcript, so that one program alone writes the session. For any other
//! session it is the agent's own ACP command, whose messages it passes on as they are.
//!
//! It finds out where a session is each time it is resumed, so whoever runs it need not know. It
//! does not ask again after that, as the agent's own command then has the session open itself.
//!
//! What is particular to an agent is in [`agent::Sessions`], and to a terminal in [`terminal`].

mod agent;
mod antigravity;
mod claude;
mod codex;
mod input;
mod send;
mod terminal;
#[cfg(all(test, unix))]
mod tmux_tests;

use crate::{Res, error::Error};
use agent::{Open, Sessions};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Write},
    process::{ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// What is in the `_meta` of the answer to resuming or loading a session if it is open in another
/// program, which shows a message as the person's own words: it is to be given only what they
/// would type there. In a list of sessions, each that is open has it, and in the `data` of an
/// error, that it is about a session open in another program.
pub(crate) const OPEN: &str = "delta-tui/open";

/// The agents whose sessions can be found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Agent {
    /// Claude Code, by claude-agent-acp
    Claude,
    /// Antigravity CLI, by agy acp
    Agy,
    /// Codex, by codex-acp
    Codex,
}

impl Agent {
    /// The words of its own ACP command.
    fn command(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["claude-agent-acp"],
            Self::Agy => &["agy", "acp"],
            Self::Codex => &["codex-acp"],
        }
    }

    fn sessions(self) -> Result<Arc<dyn Sessions>, String> {
        Ok(match self {
            Self::Claude => Arc::new(claude::Claude::from_env()?),
            Self::Agy => Arc::new(antigravity::Antigravity::from_env()?),
            Self::Codex => Arc::new(codex::Codex::from_env()?),
        })
    }
}

/// Be `agent`, with `command` the words of its own ACP command if they are not the usual ones, until
/// stdin closes.
pub(crate) fn run(agent: Agent, command: &[String]) -> Res<i32> {
    let sessions = agent.sessions().map_err(Error::Threads)?;
    let usual = || agent.command().iter().map(|word| (*word).to_owned());
    let words: Vec<String> = match command {
        [] => usual().collect(),
        words => words.to_vec(),
    };
    let mut child = Command::new(&words[0])
        .args(&words[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| {
            let program = &words[0];
            Error::Threads(match e.kind() {
                std::io::ErrorKind::NotFound => format!("{program} isn't installed"),
                _ => format!("Couldn't run {program}: {e}"),
            })
        })?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let lists = Lists::default();
    let passing_back = {
        let (lists, sessions) = (Arc::clone(&lists), Arc::clone(&sessions));
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                match mark_open(&line, &lists, &*sessions) {
                    Some(marked) => write_line(&marked),
                    None => write_line(&line),
                }
            }
        })
    };
    let mut adapter = Adapter {
        sessions,
        own: child.stdin.take(),
        elsewhere: HashSet::new(),
        answering: Arc::default(),
        lists,
    };
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if !adapter.handle(&line) {
            // The agent's own command has exited, and has said why on stderr.
            break;
        }
    }
    drop(adapter);
    let status = child.wait();
    let _ = passing_back.join();
    Ok(status.ok().and_then(|status| status.code()).unwrap_or(1))
}

/// The id of the session of an agent here that runs this process, if one does.
pub(crate) fn of_this_process() -> Option<String> {
    if cfg!(test) {
        return None;
    }
    let ancestors = terminal::ancestors(std::process::id());
    [Agent::Claude, Agent::Agy, Agent::Codex]
        .into_iter()
        .filter_map(|agent| agent.sessions().ok())
        .find_map(|sessions| run_by(&ancestors, sessions.open()))
}

/// The one of the sessions `open` that is of one of `processes`.
fn run_by(processes: &[u32], open: HashMap<String, agent::Process>) -> Option<String> {
    let mut open = open.into_iter();
    open.find(|(_, process)| processes.contains(&process.pid))
        .map(|(id, _)| id)
}

/// The ids, as JSON, of the requests for a list of sessions that have not been answered.
type Lists = Arc<Mutex<HashSet<String>>>;

/// The answer `line` with the sessions that are open marked so, if it is to one of `lists`.
fn mark_open(line: &str, lists: &Lists, sessions: &dyn Sessions) -> Option<String> {
    if lists.lock().unwrap().is_empty() {
        return None;
    }
    let mut message: Value = serde_json::from_str(line).ok()?;
    if !message["method"].is_null() || !lists.lock().unwrap().remove(&message["id"].to_string()) {
        return None;
    }
    let open = sessions.open();
    for session in message["result"]["sessions"].as_array_mut()? {
        if session["sessionId"]
            .as_str()
            .is_some_and(|id| open.contains_key(id))
        {
            session["_meta"][OPEN] = true.into();
        }
    }
    Some(message.to_string())
}

/// Write a message on stdout, whole, whichever thread it is from.
fn write_line(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

fn answer(id: &Value, result: Result<Value, String>) {
    let mut message = json!({"jsonrpc": "2.0", "id": id});
    match result {
        Ok(result) => message["result"] = result,
        Err(why) => {
            // delta tui shows it as it is, as it says what to do.
            message["error"] = json!({"code": -32000, "message": why, "data": {OPEN: true}});
        }
    }
    write_line(&message.to_string());
}

struct Adapter {
    sessions: Arc<dyn Sessions>,
    /// The stdin of the agent's own ACP command.
    own: Option<ChildStdin>,
    /// The sessions resumed that are open in another program.
    elsewhere: HashSet<String>,
    /// Whether to stop waiting for each message being answered elsewhere, by session.
    answering: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    lists: Lists,
}

impl Adapter {
    /// Do what the message `line` asks, here if it is about a session that is open elsewhere, or
    /// else by passing it on. Returns whether the agent's own command could still be passed it.
    fn handle(&mut self, line: &str) -> bool {
        let message: Value = serde_json::from_str(line).unwrap_or_default();
        let id = &message["id"];
        let session = message["params"]["sessionId"].as_str().unwrap_or_default();
        match message["method"].as_str() {
            Some("session/list") => {
                self.lists.lock().unwrap().insert(id.to_string());
            }
            Some("session/resume" | "session/load") => match self.open(session) {
                Ok(None) => {
                    self.elsewhere.remove(session);
                }
                Ok(Some(_)) => {
                    self.elsewhere.insert(session.to_owned());
                    answer(id, Ok(json!({"_meta": {OPEN: true}})));
                    return true;
                }
                Err(why) => {
                    answer(id, Err(why));
                    return true;
                }
            },
            Some("session/prompt") if self.elsewhere.contains(session) => {
                self.send(id.clone(), session, &message["params"]);
                return true;
            }
            Some("session/cancel") if self.elsewhere.contains(session) => {
                if let Some(cancelled) = self.answering.lock().unwrap().get(session) {
                    cancelled.store(true, Ordering::SeqCst);
                }
                return true;
            }
            Some(method) if self.elsewhere.contains(session) => {
                if !id.is_null() {
                    let why = format!("{method} can't be used on a session open in a terminal");
                    answer(id, Err(why));
                }
                return true;
            }
            _ => {}
        }
        self.own
            .as_mut()
            .is_some_and(|own| writeln!(own, "{line}").and_then(|()| own.flush()).is_ok())
    }

    /// The session `id`, if a program has it open, or why it can't be sent messages there.
    fn open(&self, id: &str) -> Result<Option<Open<'_>>, String> {
        let Some(process) = self.sessions.open().remove(id) else {
            return Ok(None);
        };
        let way_in = self
            .sessions
            .way_in(id, &process)
            .ok_or("its session is open in a program that delta can't type in. Close it there")?;
        Ok(Some(Open {
            sessions: &*self.sessions,
            id: id.to_owned(),
            process,
            way_in,
        }))
    }

    /// Send the message `params` has to the session `session` where it is open, on another thread,
    /// answering the request `id` once it has been answered.
    fn send(&self, id: Value, session: &str, params: &Value) {
        let (process, way_in) = match self.open(session) {
            Ok(Some(open)) => (open.process, open.way_in),
            Ok(None) => {
                return answer(
                    &id,
                    Err("its session was closed. Send the message again".into()),
                );
            }
            Err(why) => return answer(&id, Err(why)),
        };
        let blocks = params["prompt"].as_array().into_iter().flatten();
        let text: Vec<&str> = blocks.filter_map(|block| block["text"].as_str()).collect();
        let text = text.join("\n\n");
        let session = session.to_owned();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.answering
            .lock()
            .unwrap()
            .insert(session.clone(), Arc::clone(&cancelled));
        let (sessions, answering) = (Arc::clone(&self.sessions), Arc::clone(&self.answering));
        std::thread::spawn(move || {
            let open = Open {
                sessions: &*sessions,
                id: session.clone(),
                process,
                way_in,
            };
            let ended = send::send(&open, &text, &cancelled, &mut |update| {
                let params = json!({"sessionId": session, "update": update});
                let update =
                    json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
                write_line(&update.to_string());
            });
            answering.lock().unwrap().remove(&session);
            answer(
                &id,
                ended.map(|reason| json!({"stopReason": reason.as_str()})),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{agent::*, *};
    use std::path::PathBuf;

    /// Sessions of which `abc` is open.
    struct Fake;

    impl Sessions for Fake {
        fn open(&self) -> HashMap<String, Process> {
            let process = Process {
                pid: 1,
                file: PathBuf::new(),
            };
            [("abc".to_owned(), process)].into()
        }
        fn way_in(&self, _: &str, _: &Process) -> Option<WayIn> {
            None
        }
        fn doing(&self, _: &str, _: &Process) -> Doing {
            Doing::Nothing
        }
        fn transcript(&self, _: &str) -> Option<PathBuf> {
            None
        }
        fn entries(&self, _: &Value) -> Vec<Entry> {
            vec![]
        }
    }

    #[test]
    fn the_sessions_that_are_open_are_marked_in_a_list_of_them() {
        let lists = Lists::default();
        let line = r#"{"id":7,"result":{"sessions":[{"sessionId":"abc"},{"sessionId":"def"}]}}"#;
        assert_eq!(mark_open(line, &lists, &Fake), None);
        lists.lock().unwrap().insert("7".to_owned());
        assert_eq!(mark_open(r#"{"id":8,"result":{}}"#, &lists, &Fake), None);
        let marked: Value = serde_json::from_str(&mark_open(line, &lists, &Fake).unwrap()).unwrap();
        let sessions = &marked["result"]["sessions"];
        assert_eq!(sessions[0]["_meta"][OPEN], true);
        assert_eq!(sessions[1]["_meta"], Value::Null);
        assert_eq!(mark_open(line, &lists, &Fake), None, "marked twice");
    }
}
