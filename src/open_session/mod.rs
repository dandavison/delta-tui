//! `delta tui acp <agent> -- <command>`: an agent that speaks the Agent Client Protocol (ACP), which
//! answers in a session where it is. A session open in a terminal is sent the message there, as if
//! typed, and the answer is read from its transcript, so that one program alone writes the session.
//! For any other session it is `<command>`, the agent's own ACP command, whose messages it passes
//! on as they are.
//!
//! It asks where a session is as each message comes, so whoever runs it need not know.
//!
//! Every agent keeps its sessions in its own way ([`claude`]), and a terminal is asked only to show
//! its screen, paste, and press a key ([`terminal`]).

mod claude;
mod input;
mod send;
mod terminal;

use crate::{Res, error::Error};
use claude::Claude;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    process::{ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// What the answer to resuming or loading a session has in its `_meta` if the session is open in a
/// terminal, which shows a message as the person's own words: it is to be given only what they
/// would type there.
pub(crate) const IN_TERMINAL: &str = "delta-tui/in-terminal";

/// The agents whose sessions can be found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Agent {
    Claude,
}

/// Where a session is.
enum Place {
    /// In a terminal it can be sent messages in.
    Terminal(claude::Open),
    /// In use by a program that can't be sent any: why, for the person to read.
    Unreachable(String),
    /// In no program.
    Nowhere,
}

/// Be `agent`, with `command` the words of its own ACP command, until stdin closes.
pub(crate) fn run(agent: Agent, command: &[String]) -> Res<i32> {
    let Agent::Claude = agent;
    let claude = Claude::from_env().map_err(Error::Threads)?;
    let [program, args @ ..] = command else {
        unreachable!("clap requires a command");
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| Error::Threads(format!("Couldn't run {program}: {e}")))?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let passing_on = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            write_line(&line);
        }
    });
    let mut adapter = Adapter {
        claude: Arc::new(claude),
        own: child.stdin.take(),
        answering: Arc::default(),
    };
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if !adapter.handle(&line) {
            // It has exited, and what it said of why is on stderr.
            break;
        }
    }
    drop(adapter);
    let status = child.wait();
    let _ = passing_on.join();
    Ok(status.ok().and_then(|status| status.code()).unwrap_or(1))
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
        Err(why) => message["error"] = json!({"code": -32000, "message": why}),
    }
    write_line(&message.to_string());
}

/// A message being answered in a terminal.
struct Answering {
    cancelled: Arc<AtomicBool>,
}

struct Adapter {
    claude: Arc<Claude>,
    /// The stdin of the agent's own ACP command.
    own: Option<ChildStdin>,
    /// The messages being answered in terminals, by session.
    answering: Arc<Mutex<HashMap<String, Answering>>>,
}

impl Adapter {
    /// Do what the message `line` asks, here if it is about a session that is open, or else by
    /// passing it on. Returns whether the agent's own command could still be passed it.
    fn handle(&mut self, line: &str) -> bool {
        let message: Value = serde_json::from_str(line).unwrap_or_default();
        let session = message["params"]["sessionId"].as_str();
        let (Some(method), Some(session)) = (message["method"].as_str(), session) else {
            return self.pass_on(line);
        };
        let id = &message["id"];
        match method {
            "session/resume" | "session/load" => match self.claude.place_of(session) {
                Place::Terminal(_) => answer(id, Ok(json!({"_meta": {IN_TERMINAL: true}}))),
                Place::Unreachable(why) => answer(id, Err(why)),
                Place::Nowhere => return self.pass_on(line),
            },
            // Asked again, as it may have been opened since it was resumed. One that can't be reached
            // now is what the agent's own command has it open in.
            "session/prompt" => match self.claude.place_of(session) {
                Place::Terminal(open) => self.send(open, id.clone(), session, &message["params"]),
                _ => return self.pass_on(line),
            },
            "session/cancel" => {
                let answering = self.answering.lock().unwrap();
                match answering.get(session) {
                    Some(message) => message.cancelled.store(true, Ordering::SeqCst),
                    None => {
                        drop(answering);
                        return self.pass_on(line);
                    }
                }
            }
            _ => return self.pass_on(line),
        }
        true
    }

    fn pass_on(&mut self, line: &str) -> bool {
        self.own
            .as_mut()
            .is_some_and(|own| writeln!(own, "{line}").and_then(|()| own.flush()).is_ok())
    }

    /// Send the message `params` has to the session `open`, on another thread, answering the request
    /// `id` once it has been answered.
    fn send(&self, open: claude::Open, id: Value, session: &str, params: &Value) {
        let text: Vec<&str> = params["prompt"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| block["text"].as_str())
            .collect();
        let text = text.join("\n\n");
        let cancelled = Arc::new(AtomicBool::new(false));
        let session = session.to_owned();
        self.answering.lock().unwrap().insert(
            session.clone(),
            Answering {
                cancelled: Arc::clone(&cancelled),
            },
        );
        let answering = Arc::clone(&self.answering);
        std::thread::spawn(move || {
            let ended = send::send(&open, &text, &cancelled, &mut |update| {
                let params = json!({"sessionId": session, "update": update});
                write_line(
                    &json!({"jsonrpc": "2.0", "method": "session/update", "params": params})
                        .to_string(),
                );
            });
            answering.lock().unwrap().remove(&session);
            answer(
                &id,
                ended.map(|reason| json!({"stopReason": reason.as_str()})),
            );
        });
    }
}
