//! Messages to agents about a workspace's or a review's threads, and what agents write back:
//! progress, replies and answers. Both keep their threads and messages in the same tables (see
//! [`super::db`]), so this is one implementation for both: they differ only in what [`About`]
//! says, and in how their threads are printed in a message, which callers give.

use super::{
    Answered, Side, Subject, Working,
    acp::{self, Session},
    agents::{Connected, UNNAMED, connected},
    db::{self, Db, Target},
    store::{StoredAnswer, StoredComment, StoredMessage, StoredThread, new_id, replace_unfinished},
};
use crate::pr::local::{Listener, Version, active_listeners};
use crate::{Res, error::Error};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// A workspace's or a review's threads and messages, as stored.
#[derive(Default)]
pub(crate) struct Stored {
    pub threads: Vec<StoredThread>,
    pub messages: Vec<StoredMessage>,
}

/// What a target's messages are about, as messages and the commands in them say it.
#[derive(Clone)]
pub(crate) enum About {
    /// The workspace at `root`: a git worktree's, on `branch` if it is on one, or else a
    /// directory's outside git.
    Workspace {
        root: PathBuf,
        /// The repository's shared git directory, for a git worktree.
        common_dir: Option<PathBuf>,
        branch: Option<String>,
    },
    /// The review of the branch `head` into `base`, in a repository whose worktree is `workdir`,
    /// if it has one.
    Review {
        head: String,
        base: String,
        workdir: Option<PathBuf>,
        /// The repository's shared git directory.
        common_dir: PathBuf,
    },
}

impl About {
    /// What `delta tui threads` is given to act on the target.
    fn flags(&self) -> String {
        match self {
            About::Workspace {
                common_dir: Some(_),
                ..
            } => "--workspace".to_owned(),
            About::Workspace { root, .. } => {
                format!("--root {}", shell_words::quote(&root.to_string_lossy()))
            }
            About::Review { head, base, .. } => format!(
                "--head {} --base {}",
                shell_words::quote(head),
                shell_words::quote(base)
            ),
        }
    }

    /// What the target is called in messages.
    fn name(&self) -> &'static str {
        match self {
            About::Workspace { .. } => "workspace",
            About::Review { .. } => "review",
        }
    }

    /// The directory its files are in, if it has one.
    fn dir(&self) -> Option<&Path> {
        match self {
            About::Workspace { root, .. } => Some(root),
            About::Review { workdir, .. } => workdir.as_deref(),
        }
    }

    /// The whole target, as an agent is told of it.
    fn whole(&self) -> String {
        let what = match self {
            About::Workspace { .. } => "the workspace".to_owned(),
            About::Review { head, base, .. } => format!("the review of {head} into {base}"),
        };
        match self.dir() {
            Some(dir) => format!("{what} in {}", acp::from_home(dir)),
            None => what,
        }
    }

    /// What `delta tui threads reply` is given for an agent's reply, which is local-only, and
    /// what a message says of it: a reply in a review is local-only only with `--local`.
    fn reply_flags(&self) -> (String, &'static str) {
        match self {
            About::Workspace { .. } => (self.flags(), ""),
            About::Review { .. } => (format!("{} --local", self.flags()), "local-only, "),
        }
    }

    /// `message` as an agent that listens is given it: who sent it about what, what it says, then `threads`, the
    /// thread it is about, or every thread, as markdown, then how to answer it, with delta
    /// tui's commands.
    fn message_markdown(&self, message: &Message, threads: &str) -> String {
        let mut out = format!("{}\n\n{}\n", self.heading(message), message.body);
        let deleted = threads.is_empty() && message.thread.is_some();
        if deleted {
            out += "\nThe thread has been deleted since.\n";
        }
        out += threads;
        if deleted {
            return out;
        }
        let agent = message.to.as_deref().unwrap_or("<your-name>");
        let flags = self.flags();
        let (reply_flags, local_only) = self.reply_flags();
        out += &match message.thread.as_deref() {
            Some(thread) => format!(
                "\nWhile you work, show your progress in the thread at each step, not only at the \
                 start, with what you have done so far, and what you are doing now, on stdin. \
                 Each progress replaces the last, and your reply replaces it:\n\n\
                 ```sh\n\
                 delta tui threads progress {thread} {flags} --agent {agent} <<'EOF'\n\
                 <your progress>\n\
                 EOF\n\
                 ```\n\
                 \nTo answer, reply in the thread, {local_only}with the reply on stdin:\n\n\
                 ```sh\n\
                 delta tui threads reply {thread} {reply_flags} --agent {agent} <<'EOF'\n\
                 <your reply>\n\
                 EOF\n\
                 ```\n"
            ),
            None => format!(
                "\nWhile you work, show your progress in the bottom bar at each step, not only at \
                 the start, with what you have done so far, and what you are doing now, on stdin. \
                 Each progress replaces the last:\n\n\
                 ```sh\n\
                 delta tui threads progress {flags} --agent {agent} <<'EOF'\n\
                 <your progress>\n\
                 EOF\n\
                 ```\n\
                 \nTo answer a comment, reply in its thread, with the reply on stdin:\n\n\
                 ```sh\n\
                 delta tui threads reply <thread-id> {reply_flags} --agent {agent} <<'EOF'\n\
                 <your reply>\n\
                 EOF\n\
                 ```\n\
                 \nTo answer the message itself, reply with no thread id. Your answer shows in the \
                 bottom bar, so keep it short:\n\n\
                 ```sh\n\
                 delta tui threads reply {flags} --agent {agent} <<'EOF'\n\
                 <your answer>\n\
                 EOF\n\
                 ```\n\
                 \nIf you don't answer the message itself, clear the bottom bar when you have \
                 finished:\n\n\
                 ```sh\n\
                 delta tui threads progress {flags} --done\n\
                 ```\n"
            ),
        };
        out
    }

    /// The first line of `message`, saying who sent it about what.
    fn heading(&self, message: &Message) -> String {
        let about = match &message.thread {
            Some(thread) => format!(", about thread {thread}"),
            None => String::new(),
        };
        match self {
            About::Workspace { root, .. } => {
                let name = root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("workspace");
                format!(
                    "# Message from {} on workspace {name} ({}){about}",
                    message.from,
                    self.flags()
                )
            }
            About::Review { head, base, .. } => {
                let at = match message.version {
                    Some(version) => format!(" at {}", &version.head.to_string()[..7]),
                    None => String::new(),
                };
                format!(
                    "# Message from {} on {head} into {base}{at}{about}",
                    message.from
                )
            }
        }
    }
}

/// A message from the person to an agent.
#[derive(Clone)]
pub(crate) struct Message {
    pub id: String,
    pub from: String,
    pub body: String,
    /// The thread the message is about, if it is about one rather than the whole target.
    pub thread: Option<String>,
    /// The agent the message is for, if it is for one: once taken, the agent that took it.
    pub to: Option<String>,
    /// The agent the message was sent to, if it was sent to one.
    sent_to: Option<String>,
    /// For a review, the commits its diff was of when the message was sent.
    pub version: Option<Version>,
}

/// The messages to agents about a workspace's or a review's threads, and the comments agents
/// write in its threads.
pub(crate) struct Messages {
    /// The database.
    path: PathBuf,
    target: Target,
    /// Who sends the messages: the author of the comments agents write.
    reviewer: String,
    about: About,
}

impl Messages {
    pub fn new(path: PathBuf, target: Target, reviewer: String, about: About) -> Self {
        Self {
            path,
            target,
            reviewer,
            about,
        }
    }

    /// The database the messages are in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn reviewer(&self) -> &str {
        &self.reviewer
    }

    /// The target's threads and messages.
    pub fn read(&self) -> Res<Stored> {
        let Some(mut db) = Db::open_existing(&self.path)? else {
            return Ok(Stored::default());
        };
        let path = db.path().to_owned();
        let sql = |e| db::sql_error(&path, e);
        db.read(|tx| match self.target.id(tx).map_err(sql)? {
            None => Ok(Stored::default()),
            Some(id) => Ok(Stored {
                threads: db::load_threads(tx, id).map_err(sql)?,
                messages: db::load_messages(tx, id).map_err(sql)?,
            }),
        })
    }

    /// Change the target's threads and messages as `change` says.
    pub fn update(&self, change: impl FnOnce(&mut Stored)) -> Res<()> {
        let mut db = Db::open(&self.path)?;
        let path = db.path().to_owned();
        let sql = |e| db::sql_error(&path, e);
        db.write(|tx| {
            let id = self.target.id_or_insert(tx).map_err(sql)?;
            let mut stored = Stored {
                threads: db::load_threads(tx, id).map_err(sql)?,
                messages: db::load_messages(tx, id).map_err(sql)?,
            };
            change(&mut stored);
            db::save_threads(tx, id, &stored.threads).map_err(sql)?;
            db::save_messages(tx, id, &stored.messages).map_err(sql)
        })
    }

    /// Send `body` to `recipient` about `thread`, or the whole target, tagged with `label`, for a
    /// review as it is at `version`. An agent started for it is given the message with the thread,
    /// or every thread, as `threads_markdown` prints it, and is returned. `line` is the line
    /// `thread` is on now, if it is on one.
    #[allow(clippy::too_many_arguments)]
    pub fn send(
        &self,
        body: &str,
        thread: Option<&str>,
        version: Option<Version>,
        line: Option<u32>,
        recipient: Recipient,
        label: Option<&str>,
        threads_markdown: impl FnOnce() -> Res<String>,
    ) -> Res<Option<StartedMessage>> {
        if let Some(id) = thread
            && !self.read()?.threads.iter().any(|t| t.id == id)
        {
            return Err(Error::Threads(format!(
                "Couldn't send the message: no thread {id}"
            )));
        }
        let threads = match recipient {
            Recipient::Started { .. } => threads_markdown()?,
            Recipient::Listener(_) => String::new(),
        };
        let now = chrono::Local::now().fixed_offset();
        let mut started = None;
        {
            let (to, start) = match recipient {
                Recipient::Listener(to) => (to, None),
                Recipient::Started {
                    name,
                    command,
                    session,
                } => (Some(name), Some((command, session))),
            };
            let id = new_id();
            let delivered_at = match start {
                Some((command, session)) => {
                    let message = Message {
                        id: id.clone(),
                        from: self.reviewer.clone(),
                        body: body.to_owned(),
                        thread: thread.map(str::to_owned),
                        to: to.clone(),
                        sent_to: to.clone(),
                        version,
                    };
                    let dir = self.about.dir().ok_or(Error::NoRepoWorkdir)?;
                    let prompt = self.prompt(&message, line, &threads)?;
                    let recorded = session.recorded();
                    let agent = acp::start(acp::Turn {
                        name: to.clone().unwrap_or_default(),
                        command,
                        dir: dir.to_owned(),
                        session,
                        prompt,
                    })
                    .map_err(Error::Threads)?;
                    started = Some(StartedMessage {
                        message_id: id.clone(),
                        thread_id: thread.map(str::to_owned),
                        to: to.clone().unwrap_or_default(),
                        agent,
                        session: recorded,
                        wrote: false,
                        replied: false,
                    });
                    Some(now)
                }
                None => None,
            };
            let stored = StoredMessage {
                id,
                body: body.to_owned(),
                thread: thread.map(str::to_owned),
                to,
                commit: version.map(|v| v.head.to_string()).unwrap_or_default(),
                merge_base: version
                    .map(|v| v.merge_base.to_string())
                    .unwrap_or_default(),
                created_at: now,
                delivered_at,
                done_at: None,
                label: label.map(str::to_owned),
                progress: None,
                answer: None,
            };
            self.update(|messages| messages.messages.push(stored))?;
        }
        Ok(started)
    }

    /// What an agent delta tui sends `message` to is told: what the person would write in its session,
    /// which is all a session open in a terminal should show. It says what the thread is on, which is
    /// at `line` now if it is on one, then what has been said in it since the agent last wrote, and
    /// `message`'s own words. `threads` are every thread, for a message about the whole target.
    ///
    /// It says nothing of delta or of how to answer: the agent replies as it does to anyone, and
    /// delta puts the reply in the thread.
    fn prompt(&self, message: &Message, line: Option<u32>, threads: &str) -> Res<String> {
        let words = message.body.trim();
        let Some(id) = &message.thread else {
            return Ok(format!(
                "{words}\n\nAbout {}\n{threads}",
                self.about.whole()
            ));
        };
        let stored = self.read()?;
        let thread =
            stored.threads.iter().find(|t| t.id == *id).ok_or_else(|| {
                Error::Threads(format!("Couldn't send the message: no thread {id}"))
            })?;
        let anchor = &thread.anchor;
        let commit = commit_of(thread).map(|oid| oid[..oid.len().min(7)].to_owned());
        let in_commit = match &self.about {
            About::Workspace { .. } => commit.clone(),
            About::Review { workdir, .. } => message
                .version
                .map(|version| version.head)
                .filter(|head| checked_out(workdir.as_deref()) != Some(*head))
                .map(|head| head.to_string()[..7].to_owned()),
        }
        .map_or(String::new(), |commit| format!(" in commit {commit}"));
        let path = || match self.about.dir() {
            Some(dir) => acp::from_home(&dir.join(&anchor.path)),
            None => anchor.path.clone(),
        };
        let on = match (thread.subject, commit) {
            (Subject::Line, _) => {
                let last = line.unwrap_or(anchor.line);
                let lines = match anchor.start_line_at(last) {
                    Some(first) => format!("{first}-{last}"),
                    None => last.to_string(),
                };
                let removed = match anchor.side {
                    Side::Old => " (removed)",
                    Side::New => "",
                };
                format!("{}:{lines}{removed}{in_commit}", path())
            }
            (Subject::File, _) => format!("{}{in_commit}", path()),
            (Subject::Commit, Some(commit)) => format!("commit {commit}"),
            (Subject::PrBody, _) => "the PR's description".to_owned(),
            (Subject::Walkthrough, _) => "the walkthrough".to_owned(),
            (Subject::Review | Subject::Commit, _) => self.about.whole(),
        };
        let mut out = format!("Comment on {on}\n");
        if !anchor.text.is_empty() {
            out += "\n";
            for line in &anchor.text {
                out += format!("> {line}").trim_end();
                out += "\n";
            }
        }
        let last = thread
            .comments
            .iter()
            .rposition(|c| c.agent.is_some() && c.agent == message.to && !c.unfinished);
        for comment in &thread.comments[last.map_or(0, |last| last + 1)..] {
            if comment.unfinished {
                continue;
            }
            let who = comment.agent.as_ref().unwrap_or(&comment.author);
            let says = match *who == self.reviewer {
                true => String::new(),
                false => format!("{who}: "),
            };
            out += &format!("\n{says}{}\n", comment.body.trim());
        }
        if words != RESPOND {
            out += &format!("\n{words}\n");
        }
        Ok(out)
    }

    /// Whom a message about `thread`, or a new thread, sent from the command line, goes to: only an
    /// agent that listens, as only delta tui starts agents. Refused, before a comment is written with
    /// it, where delta tui would have to choose.
    pub fn listener_for(&self, thread: Option<&str>) -> Res<Recipient> {
        match self.destination(thread, &BTreeMap::new())? {
            Destination::Known(Recipient::Listener(to)) => Ok(Recipient::Listener(to)),
            Destination::Known(Recipient::Started { .. }) => Err(Error::Threads(
                "Couldn't send: the thread's session is reached from delta tui. Send it from there"
                    .to_owned(),
            )),
            Destination::Choose => Err(Error::Threads(
                "Couldn't send: several agents are listening. Send it from delta tui, to choose one"
                    .to_owned(),
            )),
        }
    }

    /// Send a message asking the agent to respond to `thread_id`, as saving a comment with a
    /// message does in delta tui. The message waits for `threads listen`: no agent is started.
    pub fn ask_to_respond(&self, thread_id: &str, version: Option<Version>) -> Res<()> {
        let recipient = self.listener_for(Some(thread_id))?;
        self.send(
            RESPOND,
            Some(thread_id),
            version,
            None,
            recipient,
            None,
            || unreachable!("no command is run"),
        )?;
        Ok(())
    }

    /// `message` as `delta tui threads listen` prints it (see [`About::message_markdown`]).
    pub fn message_markdown(&self, message: &Message, threads: &str) -> String {
        self.about.message_markdown(message, threads)
    }

    /// The agents connected: listening for messages about the target, or working on one.
    pub fn connected(&self) -> Res<Vec<Connected>> {
        self.connected_to(&self.read()?)
    }

    fn connected_to(&self, stored: &Stored) -> Res<Vec<Connected>> {
        Ok(connected(
            self.listeners()?,
            &[(&stored.threads, &stored.messages)],
            chrono::Local::now().fixed_offset(),
        ))
    }

    /// The agents listening for messages about the target. None are known of outside git, or in a
    /// worktree that is not on a branch, where listeners are not recorded.
    pub fn listeners(&self) -> Res<Vec<Listener>> {
        match &self.about {
            About::Workspace {
                common_dir: Some(common_dir),
                branch: Some(branch),
                ..
            } => active_listeners(common_dir, branch, Some(branch)),
            About::Workspace { .. } => Ok(vec![]),
            About::Review {
                common_dir,
                head,
                base,
                ..
            } => active_listeners(common_dir, head, Some(base)),
        }
    }

    /// Where a message about `thread`, or the whole target, goes, of `agents`, by name with their
    /// commands, delta tui can start. A thread has one session: that of the agent that last wrote in
    /// it, or was last sent a message about it. With none, the person chooses, unless there is no
    /// choice: with no agents to start, the one agent listening, or with none, whichever listens
    /// first.
    pub fn destination(
        &self,
        thread: Option<&str>,
        agents: &BTreeMap<String, String>,
    ) -> Res<Destination> {
        let stored = self.read()?;
        let known = |name: &str, session: Option<&str>| match session.and_then(Session::of_comment)
        {
            Some(session) => match agents.get(name) {
                Some(command) => Ok(Recipient::Started {
                    name: name.to_owned(),
                    command: command.clone(),
                    session,
                }),
                None => Err(Error::Threads(format!(
                    "Couldn't send: {name}, whose session the thread is in, isn't one of your agents"
                ))),
            },
            None => Ok(Recipient::Listener(Some(name.to_owned()))),
        };
        if let Some(id) = thread {
            let wrote = stored
                .threads
                .iter()
                .filter(|t| t.id == id)
                .flat_map(|t| t.comments.iter().rev())
                .find(|c| c.agent.is_some());
            if let Some(comment) = wrote {
                let name = comment.agent.as_deref().expect("found by its agent");
                return Ok(Destination::Known(known(name, comment.session.as_deref())?));
            }
            // A listener that took a message about it and hasn't written in it yet.
            let sent = stored
                .messages
                .iter()
                .rev()
                .filter(|m| m.thread.as_deref() == Some(id))
                .find_map(|m| m.to.as_deref());
            if let Some(name) = sent.filter(|name| !agents.contains_key(*name)) {
                return Ok(Destination::Known(Recipient::Listener(Some(
                    name.to_owned(),
                ))));
            }
        }
        let listeners = self.listeners()?;
        Ok(match listeners.as_slice() {
            [] if agents.is_empty() => Destination::Known(Recipient::Listener(None)),
            [only] if agents.is_empty() => Destination::Known(Recipient::Listener(Some(
                only.agent.clone().unwrap_or_else(|| UNNAMED.to_owned()),
            ))),
            _ => Destination::Choose,
        })
    }

    /// The messages for `agent` that no `listen` has printed, marked printed, and as being for
    /// `agent`.
    pub fn take(&self, agent: Option<&str>) -> Res<Vec<Message>> {
        let waiting = |m: &StoredMessage| {
            message_matches_listener(m.to.as_deref(), agent) && m.delivered_at.is_none()
        };
        // Looked for first without writing, which would wake every listener.
        if !self.read()?.messages.iter().any(waiting) {
            return Ok(vec![]);
        }
        let now = chrono::Local::now().fixed_offset();
        let mut taken = vec![];
        let mut unreadable = None;
        self.update(|stored| {
            for message in stored.messages.iter_mut().filter(|m| waiting(m)) {
                let version = match version_of(message) {
                    Ok(version) => version,
                    Err(e) => {
                        unreadable = Some(e);
                        continue;
                    }
                };
                message.delivered_at = Some(now);
                let sent_to = std::mem::replace(&mut message.to, agent.map(str::to_owned));
                taken.push(Message {
                    id: message.id.clone(),
                    from: self.reviewer.clone(),
                    body: message.body.clone(),
                    thread: message.thread.clone(),
                    to: message.to.clone(),
                    sent_to,
                    version,
                });
            }
        })?;
        if let Some(e) = unreadable {
            self.undeliver(&taken)?;
            return Err(e);
        }
        Ok(taken)
    }

    /// Make `messages`, which `listen` took but couldn't print, waiting again.
    pub fn undeliver(&self, messages: &[Message]) -> Res<()> {
        self.update(|stored| undeliver_messages(&mut stored.messages, messages))
    }

    /// Write `body` as `agent`'s unfinished comment in the thread `thread_id`, local-only, in
    /// place of its unfinished comment there, if it has one. Its reply replaces it.
    pub fn progress(
        &self,
        thread_id: &str,
        body: &str,
        agent: Option<&str>,
        session: Option<&str>,
    ) -> Res<()> {
        let Some(agent) = agent else {
            return Err(Error::Threads(
                "Couldn't write the progress: give --agent".to_owned(),
            ));
        };
        let comment = self.agent_comment(body, agent, session, true);
        if !self.put_agent_comment(thread_id, comment, None)? {
            return Err(Error::Threads(format!(
                "Couldn't write the progress: there is no thread {thread_id}"
            )));
        }
        Ok(())
    }

    /// Record `agent`'s progress, as an agent delta tui started, in the thread
    /// `thread_id`, if it is still there, or on the message about the whole target.
    fn record_progress(
        &self,
        thread_id: Option<&str>,
        body: &str,
        agent: &str,
        session: Option<&str>,
    ) -> Res<()> {
        match thread_id {
            Some(thread_id) => {
                let comment = self.agent_comment(body, agent, session, true);
                self.put_agent_comment(thread_id, comment, None)?;
                Ok(())
            }
            None => self.update(|stored| {
                set_pr_progress(&mut stored.messages, "agent", body, Some(agent));
            }),
        }
    }

    /// Record `agent`'s reply, as an agent delta tui started, in the thread
    /// `thread_id`, if it is still there, and mark the message `message_id` done.
    fn record_reply(
        &self,
        thread_id: &str,
        body: &str,
        agent: &str,
        session: Option<&str>,
        message_id: &str,
    ) -> Res<()> {
        let comment = self.agent_comment(body, agent, session, false);
        self.put_agent_comment(thread_id, comment, Some(message_id))?;
        Ok(())
    }

    /// Record `body` as `agent`'s answer to the message `message_id`, about the whole target.
    fn record_answer(&self, message_id: &str, body: &str, agent: &str) -> Res<()> {
        let now = chrono::Local::now().fixed_offset();
        self.update(|stored| {
            if let Some(m) = stored.messages.iter_mut().find(|m| m.id == message_id) {
                m.answer = Some(StoredAnswer {
                    body: body.to_owned(),
                    agent: Some(agent.to_owned()),
                    at: now,
                });
                m.done_at = Some(now);
            }
        })
    }

    /// Record `event`, from the agent started for `started`, a message sent from here: its progress
    /// and reply in the message's thread, or on the message about the whole target, and the message
    /// done once it exits. One that fails without writing anything leaves no message.
    pub fn record(&self, started: &mut StartedMessage, event: AgentEvent) -> Recorded {
        let session = started.session.clone();
        let session = session.as_deref();
        let id = started.message_id.as_str();
        let thread = started.thread_id.as_deref();
        let agent = started.to.as_str();
        let mut recorded = Recorded::default();
        let stored = match event {
            AgentEvent::Session(id) => {
                started.session = Some(acp::recorded(&id));
                Ok(())
            }
            AgentEvent::Waiting => self.record_waiting(thread, agent, session),
            AgentEvent::Progress(body) => {
                started.wrote = true;
                self.record_progress(thread, &body, agent, session)
            }
            AgentEvent::Reply(body) => {
                started.wrote = true;
                started.replied = true;
                match thread {
                    Some(thread) => self.record_reply(thread, &body, agent, session, id),
                    None => self.record_answer(id, &body, agent),
                }
            }
            AgentEvent::Exited { failed } => {
                recorded.exited = true;
                recorded.cancelled = started.agent.cancelled.load(Ordering::SeqCst);
                match failed {
                    // What it had said stays, as its session is kept with it, for the next message to
                    // continue.
                    _ if recorded.cancelled && started.wrote => self.finish(id),
                    _ if recorded.cancelled => self.discard(id, thread),
                    Some(why) => {
                        recorded.errors.push(Error::Threads(why));
                        match started.wrote {
                            true => self.finish(id),
                            false => self.discard(id, thread),
                        }
                    }
                    None => Ok(()),
                }
            }
        };
        recorded.errors.extend(stored.err());
        recorded
    }

    /// A local-only comment saying `body`, by `agent`.
    fn agent_comment(
        &self,
        body: &str,
        agent: &str,
        session: Option<&str>,
        unfinished: bool,
    ) -> StoredComment {
        StoredComment {
            id: new_id(),
            review: None,
            author: self.reviewer.clone(),
            agent: Some(agent.to_owned()),
            session: session.map(str::to_owned),
            body: body.to_owned(),
            created_at: chrono::Local::now().fixed_offset(),
            github: None,
            url: None,
            posting_since: None,
            reactions: vec![],
            unfinished,
        }
    }

    /// Put `comment` in the thread `thread_id` in place of its agent's unfinished comment there,
    /// if it has one, and mark the message `done` done, if given. Returns whether the thread is
    /// there.
    fn put_agent_comment(
        &self,
        thread_id: &str,
        comment: StoredComment,
        done: Option<&str>,
    ) -> Res<bool> {
        let now = chrono::Local::now().fixed_offset();
        let mut found = false;
        self.update(|stored| {
            if let Some(thread) = stored.threads.iter_mut().find(|t| t.id == thread_id) {
                replace_unfinished(thread, comment);
                found = true;
            }
            if let Some(done) = done
                && let Some(m) = stored.messages.iter_mut().find(|m| m.id == done)
            {
                m.done_at = Some(now);
            }
        })?;
        Ok(found)
    }

    /// Stop the agent started for `started` as delta tui quits, leaving what it had said.
    pub fn stop(&self, started: &StartedMessage) -> Res<()> {
        started.agent.cancel();
        self.finish(&started.message_id)
    }

    /// Mark the message `message_id` done.
    fn finish(&self, message_id: &str) -> Res<()> {
        let now = chrono::Local::now().fixed_offset();
        self.update(|stored| {
            if let Some(m) = stored.messages.iter_mut().find(|m| m.id == message_id) {
                m.done_at = Some(now);
            }
        })
    }

    /// Remove the message `message_id`, as when an agent fails before writing anything, with what says
    /// in the thread `thread_id` that it was waiting.
    fn discard(&self, message_id: &str, thread_id: Option<&str>) -> Res<()> {
        self.update(|stored| {
            stored.messages.retain(|m| m.id != message_id);
            for thread in &mut stored.threads {
                if Some(thread.id.as_str()) == thread_id {
                    thread
                        .comments
                        .retain(|c| !(c.unfinished && c.body == WAITING));
                }
            }
        })
    }

    /// Say in the thread `thread_id` that a message in it waits for `agent` to answer another,
    /// unless it is that other one's thread, which has what the agent says of it.
    fn record_waiting(
        &self,
        thread_id: Option<&str>,
        agent: &str,
        session: Option<&str>,
    ) -> Res<()> {
        let is_its_thread = |t: &StoredThread| {
            let at_work = |c: &StoredComment| c.unfinished && c.agent.as_deref() == Some(agent);
            Some(t.id.as_str()) == thread_id && t.comments.iter().any(at_work)
        };
        if self.read()?.threads.iter().any(is_its_thread) {
            return Ok(());
        }
        self.record_progress(thread_id, WAITING, agent, session)
    }

    /// Record `agent`'s progress on the latest message about the whole target, for the bottom
    /// bar.
    pub fn whole_progress(&self, body: &str, agent: Option<&str>) -> Res<()> {
        let body = body.trim();
        if body.is_empty() {
            return Err(Error::Threads(
                "Progress message cannot be empty".to_owned(),
            ));
        }
        self.update(|stored| set_pr_progress(&mut stored.messages, "agent", body, agent))
    }

    /// Record `agent`'s answer to the latest message about the whole target, for the bottom bar.
    pub fn answer(&self, body: &str, agent: Option<&str>) -> Res<()> {
        let mut result = Ok(());
        self.update(|stored| {
            result = answer_whole_message(&mut stored.messages, body, agent, self.about.name());
        })?;
        result.map_err(Error::Threads)
    }

    /// Mark the messages about the whole target done, clearing the bottom bar.
    pub fn finish_whole(&self) -> Res<()> {
        self.update(|stored| finish_pr_messages(&mut stored.messages))
    }

    /// The messages agents are working on, or that wait for an agent.
    pub fn working(&self) -> Res<Vec<Working>> {
        Ok(working_messages(&self.read()?.messages))
    }

    /// Agents' answers to messages about the whole target.
    pub fn answers(&self) -> Res<Vec<Answered>> {
        Ok(answered_messages(&self.read()?.messages))
    }
}

/// The commit `thread` is on, if it is on one.
fn commit_of(thread: &StoredThread) -> Option<String> {
    let anchor = &thread.anchor;
    anchor
        .commit_anchor
        .as_ref()
        .map(|c| c.oid.as_str())
        .filter(|oid| !oid.is_empty())
        .or_else(|| (!anchor.commit.is_empty()).then_some(anchor.commit.as_str()))
        .map(str::to_owned)
}

/// The commit checked out in the worktree `dir`.
fn checked_out(dir: Option<&Path>) -> Option<git2::Oid> {
    let repo = git2::Repository::open(dir?).ok()?;
    repo.head().ok()?.target()
}

/// For a message about a review, the commits the review's diff was of when it was sent.
fn version_of(message: &StoredMessage) -> Res<Option<Version>> {
    if message.commit.is_empty() && message.merge_base.is_empty() {
        return Ok(None);
    }
    let oid = |id: &str| {
        crate::git::oid(id).map_err(|e| {
            Error::Threads(format!(
                "Couldn't read message {}: {id} is not a commit id: {e}",
                message.id
            ))
        })
    };
    Ok(Some(Version {
        head: oid(&message.commit)?,
        merge_base: oid(&message.merge_base)?,
    }))
}

/// Wait for messages for `agent` that no `listen` has printed in any of `targets`, waking when
/// another delta commits to one of their databases. Each is given with the index of its target.
pub(crate) fn wait(targets: &[&Messages], agent: Option<&str>) -> Res<Vec<(usize, Message)>> {
    // Before looking, so that a message sent after looking is waited for.
    let mut commits = db::Commits::new(targets.iter().map(|t| t.path().to_owned()))?;
    loop {
        let mut messages = vec![];
        for (i, target) in targets.iter().enumerate() {
            messages.extend(target.take(agent)?.into_iter().map(|m| (i, m)));
        }
        if !messages.is_empty() {
            return Ok(messages);
        }
        commits.wait()?;
    }
}

/// What a message asks when it says nothing more than the comments in its thread do.
pub(crate) const RESPOND: &str = "Please respond to this thread";

/// Active messages agents are working on or queued waiting for an agent.
fn working_messages(messages: &[StoredMessage]) -> Vec<Working> {
    messages
        .iter()
        .filter(|message| message.done_at.is_none())
        .map(|message| Working {
            thread: message.thread.clone(),
            to: message.to.clone(),
            since: message.delivered_at.unwrap_or(message.created_at),
            delivered: message.delivered_at.is_some(),
            label: message.label.clone(),
            progress: message.progress.clone(),
        })
        .collect()
}

/// Record a live progress line for the latest active PR-wide message, or insert one if the agent
/// was invoked out-of-band (without `@`/`@@`).
fn set_pr_progress(
    messages: &mut Vec<StoredMessage>,
    label: &str,
    progress: &str,
    agent: Option<&str>,
) {
    let now = chrono::Local::now().fixed_offset();
    let trimmed = progress.trim();
    if let Some(msg) = messages
        .iter_mut()
        .rev()
        .find(|m| m.thread.is_none() && m.done_at.is_none())
    {
        msg.delivered_at.get_or_insert(now);
        msg.label.get_or_insert_with(|| label.to_owned());
        msg.progress = Some(trimmed.to_owned());
        return;
    }
    messages.push(StoredMessage {
        id: new_id(),
        body: String::new(),
        thread: None,
        to: agent.map(str::to_owned),
        commit: String::new(),
        merge_base: String::new(),
        created_at: now,
        delivered_at: Some(now),
        done_at: None,
        label: Some(label.to_owned()),
        progress: Some(trimmed.to_owned()),
        answer: None,
    });
}

/// Record `agent`'s answer `body` to the latest message about the whole target that is not done,
/// and mark the message done. `what` is what the target is called in the error, when there is no
/// such message.
fn answer_whole_message(
    messages: &mut [StoredMessage],
    body: &str,
    agent: Option<&str>,
    what: &str,
) -> Result<(), String> {
    let now = chrono::Local::now().fixed_offset();
    let Some(message) = messages
        .iter_mut()
        .rev()
        .find(|m| m.thread.is_none() && m.done_at.is_none())
    else {
        return Err(format!(
            "Couldn't answer: no message about the whole {what} is waiting for an answer. To \
             answer a comment, give its thread's id."
        ));
    };
    message.answer = Some(StoredAnswer {
        body: body.trim().to_owned(),
        agent: agent.map(str::to_owned),
        at: now,
    });
    message.done_at = Some(now);
    Ok(())
}

/// Mark done the messages about `thread_id` that `agent` could have been given, and was, now that
/// it has replied in the thread: those addressed to it or to any agent. A message addressed to
/// another agent stays open until that agent replies.
pub(crate) fn finish_answered(messages: &mut [StoredMessage], thread_id: &str, agent: &str) {
    let now = chrono::Local::now().fixed_offset();
    for m in messages.iter_mut().filter(|m| {
        m.thread.as_deref() == Some(thread_id)
            && m.to.as_deref().is_none_or(|to| to == agent)
            && m.delivered_at.is_some()
            && m.done_at.is_none()
    }) {
        m.done_at = Some(now);
    }
}

/// Agents' answers to messages about the whole target.
fn answered_messages(messages: &[StoredMessage]) -> Vec<Answered> {
    messages
        .iter()
        .filter_map(|message| {
            let answer = message.answer.as_ref()?;
            Some(Answered {
                message: message.id.clone(),
                agent: answer.agent.clone(),
                body: answer.body.clone(),
                at: answer.at,
            })
        })
        .collect()
}

/// Mark all active PR-wide messages done (e.g. when a walkthrough chapter is saved).
pub(crate) fn finish_pr_messages(messages: &mut [StoredMessage]) {
    let now = chrono::Local::now().fixed_offset();
    for msg in messages
        .iter_mut()
        .filter(|m| m.thread.is_none() && m.done_at.is_none())
    {
        msg.done_at = Some(now);
    }
}

/// Mark `taken` as undelivered again, and for whom they were sent to (used if printing failed).
fn undeliver_messages(messages: &mut [StoredMessage], taken: &[Message]) {
    for message in messages {
        if let Some(taken) = taken.iter().find(|taken| taken.id == message.id) {
            message.delivered_at = None;
            message.to = taken.sent_to.clone();
        }
    }
}

/// Whether a message for `to` is for a listener with `--agent` `agent`.
fn message_matches_listener(to: Option<&str>, agent: Option<&str>) -> bool {
    match to {
        None => true,
        Some(target) => agent.unwrap_or(UNNAMED) == target,
    }
}

/// The session a message is for.
#[derive(Clone, Debug)]
pub(crate) enum Recipient {
    /// That of the agent that listens for it: the one of this name, or whichever listens first.
    Listener(Option<String>),
    /// A session delta tui sends it to, by starting the agent `name` with `command`.
    Started {
        name: String,
        command: String,
        session: Session,
    },
}

/// Where a message goes.
#[derive(Clone, Debug)]
pub(crate) enum Destination {
    Known(Recipient),
    /// To the session the person chooses.
    Choose,
}

/// What is shown for a message that waits for its agent.
const WAITING: &str = "Waiting for its answer to another message";

/// What comes of an agent delta tui started.
pub(crate) enum AgentEvent {
    /// The id of its session.
    Session(String),
    /// It waits for the agent to answer another message in the session.
    Waiting,
    Progress(String),
    Reply(String),
    Exited {
        /// What to tell the person, if it failed.
        failed: Option<String>,
    },
}

/// An agent delta tui started, running.
pub(crate) struct StartedAgent {
    pub pid: u32,
    pub cancelled: Arc<AtomicBool>,
    pub events: std::sync::mpsc::Receiver<AgentEvent>,
}

impl StartedAgent {
    /// Ask it to stop, by sending `SIGTERM` to its process group.
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        // SAFETY: kill(2) with a negative pid signals a process group and touches no memory.
        unsafe {
            libc::kill(-(self.pid as libc::pid_t), libc::SIGTERM);
        }
    }
}

/// A message to an agent delta tui started for it, which is running.
pub(crate) struct StartedMessage {
    pub message_id: String,
    pub thread_id: Option<String>,
    /// The agent's name.
    pub to: String,
    pub agent: StartedAgent,
    /// The agent's session, once known, as comments record it.
    pub session: Option<String>,
    /// Whether the agent has written progress or a reply.
    wrote: bool,
    /// Whether it has written a reply.
    pub replied: bool,
}

/// What [`Messages::record`] made of an event from an agent.
#[derive(Default)]
pub(crate) struct Recorded {
    /// Whether the agent has exited.
    pub exited: bool,
    /// Whether it exited because it was cancelled.
    pub cancelled: bool,
    /// What went wrong: the agent failing, or what it wrote not being stored.
    pub errors: Vec<Error>,
}
