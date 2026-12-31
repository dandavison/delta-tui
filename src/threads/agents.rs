//! The agents connected to a workspace or review: those listening for its messages, and those
//! working on one. Nothing records that an agent is connected: it is known from the listeners
//! running and from the messages agents have taken and not finished.

use super::session_names;
use super::store::{StoredMessage, StoredThread};
use crate::pr::local::Listener;

/// How long an agent working on a message counts as connected after it was last seen: when it took
/// the message, or last wrote a comment or its progress. An agent that has stopped can't be told
/// from one that is working without saying so.
pub(crate) const SEEN_FOR: chrono::Duration = chrono::Duration::minutes(10);

/// What an agent that gave no name is called.
pub(crate) const UNNAMED: &str = "agent";

/// An agent listening for messages, or working on one.
#[derive(Clone, Debug)]
pub(crate) struct Connected {
    /// The name it gave, if it gave one.
    pub name: Option<String>,
    /// Where it runs, if it said.
    pub session: Option<String>,
    /// The base it gave, if it listens to one review, or to the workspace alone.
    pub base: Option<String>,
    /// When it began to listen, or took the message.
    pub since: chrono::DateTime<chrono::FixedOffset>,
    /// Whether it is listening, rather than working.
    pub listening: bool,
}

impl Connected {
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(UNNAMED)
    }

    /// What it is doing, and what its session is called, if that is known.
    pub fn note(&self) -> String {
        let called = session_names::name(self.name(), self.session.as_deref());
        note(self.name(), Some(self.doing()), called)
    }

    pub fn doing(&self) -> &'static str {
        if self.listening {
            "listening"
        } else {
            "working"
        }
    }
}

/// What is said of the agent `name`: what it is `doing`, and what its session is `called`.
pub(crate) fn note(name: &str, doing: Option<&str>, called: Option<String>) -> String {
    match (doing, called) {
        (Some(doing), Some(called)) => format!("{name}: {doing}, {called}"),
        (Some(said), None) => format!("{name}: {said}"),
        (None, Some(called)) => format!("{name}: {called}"),
        (None, None) => name.to_owned(),
    }
}

/// The agents connected at `now`: `listeners`, then the others working on a message of `targets`,
/// each the threads and messages of a workspace or review.
pub(crate) fn connected(
    listeners: Vec<Listener>,
    targets: &[(&[StoredThread], &[StoredMessage])],
    now: chrono::DateTime<chrono::FixedOffset>,
) -> Vec<Connected> {
    let mut agents: Vec<Connected> = listeners
        .into_iter()
        .map(|listener| Connected {
            name: listener.agent,
            session: listener.session,
            base: listener.base,
            since: listener.started_at,
            listening: true,
        })
        .collect();
    for (threads, messages) in targets {
        for message in messages.iter().filter(|m| m.done_at.is_none()) {
            let Some(since) = message.delivered_at else {
                continue;
            };
            let name = &message.to;
            if agents.iter().any(|agent| agent.name == *name) {
                continue;
            }
            let comments = || {
                threads
                    .iter()
                    .flat_map(|thread| &thread.comments)
                    .filter(|c| name.is_some() && c.agent == *name)
            };
            let seen = comments().map(|c| c.created_at).max();
            if now - seen.map_or(since, |seen| seen.max(since)) >= SEEN_FOR {
                continue;
            }
            agents.push(Connected {
                name: name.clone(),
                session: comments()
                    .filter(|c| c.session.is_some())
                    .max_by_key(|c| c.created_at)
                    .and_then(|c| c.session.clone()),
                base: None,
                since,
                listening: false,
            });
        }
    }
    agents
}
