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
    io,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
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

    /// What `delta tui threads reply` is given for an agent's reply, which is local-only, and
    /// what a message says of it: a reply in a review is local-only only with `--local`.
    fn reply_flags(&self) -> (String, &'static str) {
        match self {
            About::Workspace { .. } => (self.flags(), ""),
            About::Review { .. } => (format!("{} --local", self.flags()), "local-only, "),
        }
    }

    /// `message` as an agent is given it: who sent it about what, what it says, then `threads`, the
    /// thread it is about, or every thread, as markdown, then how to `answer` it.
    fn message_markdown(&self, message: &Message, threads: &str, answer: Answer) -> String {
        let mut out = format!("{}\n\n{}\n", self.heading(message), message.body);
        let deleted = threads.is_empty() && message.thread.is_some();
        if deleted {
            out += "\nThe thread has been deleted since.\n";
        }
        out += threads;
        if deleted {
            return out;
        }
        if matches!(answer, Answer::InBand { .. }) && message.thread.is_some() {
            out += "\nAnswer directly in your response; your answer will be posted as a reply in \
                    this thread. Do not run `delta tui threads reply` or `delta tui threads \
                    progress`.\n";
            return out;
        }
        let mut agent = message.to.as_deref().unwrap_or("<your-name>").to_owned();
        let started = match answer {
            Answer::InBand {
                session: Some(session),
            } => {
                agent += &format!(" --agent-session {}", shell_words::quote(&session));
                true
            }
            _ => false,
        };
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
            // Its progress and answer are read as it works.
            None if started => format!(
                "\nTo answer a comment, reply in its thread, with the reply on stdin:\n\n\
                 ```sh\n\
                 delta tui threads reply <thread-id> {reply_flags} --agent {agent} <<'EOF'\n\
                 <your reply>\n\
                 EOF\n\
                 ```\n\
                 \nGive the same `--agent` and `--agent-session` to `threads comment`. Your last \
                 message is shown as your answer to this one, in the bottom bar, so keep it short. \
                 Do not run `delta tui threads listen`, `delta tui threads progress`, or `delta tui \
                 threads reply` with no thread id.\n"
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

    /// Send `body` to an agent about `thread`, or the whole target, tagged with `label`, for a
    /// review as it is at `version`, by `route`: a copy to each agent it mentions at its start. A
    /// command or agent started for a copy is given the message with the thread, or every thread,
    /// as `threads_markdown` prints it. `line` is the line `thread` is on now, if it is on one.
    #[allow(clippy::too_many_arguments)]
    pub fn send(
        &self,
        body: &str,
        thread: Option<&str>,
        version: Option<Version>,
        line: Option<u32>,
        route: Route,
        label: Option<&str>,
        threads_markdown: impl FnOnce() -> Res<String>,
    ) -> Res<Vec<StartedMessage>> {
        let thread_commit = match thread {
            Some(id) => {
                let stored = self.read()?;
                let thread = stored.threads.iter().find(|t| t.id == id).ok_or_else(|| {
                    Error::Threads(format!("Couldn't send the message: no thread {id}"))
                })?;
                commit_of(thread)
            }
            None => None,
        };
        let copies: Vec<(Option<String>, Option<Run>)> = match route {
            // It finds the agent itself, unless one is mentioned.
            Route::Command(command) => mentioned(body)?
                .into_iter()
                .map(|to| (to, Some(Run::Command(command.clone()))))
                .collect(),
            Route::Agents(recipients) => recipients
                .into_iter()
                .map(|recipient| match recipient {
                    Recipient::Listener(to) => Ok((to, None)),
                    Recipient::OneOf(agents) => Err(which_agent(agents.keys().map(String::as_str))),
                    Recipient::Started {
                        name,
                        command,
                        session,
                    } => Ok((
                        Some(name),
                        Some(Run::Agent(command, session.unwrap_or(Session::New))),
                    )),
                })
                .collect::<Res<_>>()?,
        };
        let threads = match copies.iter().any(|(_, run)| run.is_some()) {
            true => threads_markdown()?,
            false => String::new(),
        };
        let commit = version.map(|v| v.head.to_string()).or(thread_commit);
        let flags = self.about.flags();
        let now = chrono::Local::now().fixed_offset();
        let mut to_store = vec![];
        let mut started = vec![];
        for (to, run) in copies {
            let id = new_id();
            let delivered_at = match run {
                Some(run) => {
                    let message = Message {
                        id: id.clone(),
                        from: self.reviewer.clone(),
                        body: body.to_owned(),
                        thread: thread.map(str::to_owned),
                        to: to.clone(),
                        sent_to: to.clone(),
                        version,
                    };
                    let (dir, branch) = match &self.about {
                        About::Workspace { root, branch, .. } => (root, branch.as_deref()),
                        About::Review { head, workdir, .. } => (
                            workdir.as_ref().ok_or(Error::NoRepoWorkdir)?,
                            Some(head.as_str()),
                        ),
                    };
                    let (spawned, session) = match run {
                        Run::Command(command) => {
                            let ctx = SendMessageContext {
                                branch,
                                agent: to.as_deref(),
                                commit: commit.as_deref(),
                                thread,
                                target: &flags,
                            };
                            let answer = Answer::InBand { session: None };
                            let text = self.about.message_markdown(&message, &threads, answer);
                            let spawned = spawn_message_command(
                                "send-message-command",
                                dir,
                                &ctx,
                                &command,
                                &text,
                            )?;
                            (spawned, None)
                        }
                        Run::Agent(command, session @ Session::Live(_)) => {
                            let ctx = SendMessageContext {
                                branch,
                                agent: to.as_deref(),
                                commit: commit.as_deref(),
                                thread,
                                target: &flags,
                            };
                            let text = self.conversation_text(&message, line, &threads)?;
                            let spawned =
                                spawn_message_command(LIVE_SETTING, dir, &ctx, &command, &text)?;
                            (spawned, Some(session))
                        }
                        Run::Agent(command, session) => {
                            let typed = self.conversation_text(&message, line, &threads)?;
                            let (about, threads) = (self.about.clone(), threads.clone());
                            let spawned = acp::start(acp::Turn {
                                name: message.to.clone().unwrap_or_default(),
                                command,
                                dir: dir.clone(),
                                session: session.clone(),
                                typed,
                                prompt: Box::new(move |session| {
                                    let session = Some(acp::recorded(session));
                                    let answer = Answer::InBand { session };
                                    about.message_markdown(&message, &threads, answer)
                                }),
                            })
                            .map_err(Error::Threads)?;
                            (spawned, Some(session))
                        }
                    };
                    started.push(StartedMessage {
                        message_id: id.clone(),
                        thread_id: thread.map(str::to_owned),
                        agent: to.clone(),
                        spawned,
                        session: session.as_ref().and_then(Session::recorded),
                        by_delta: session.is_some(),
                        wrote: false,
                        replied: false,
                    });
                    Some(now)
                }
                None => None,
            };
            to_store.push(StoredMessage {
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
            });
        }
        self.update(|stored| stored.messages.extend(to_store))?;
        Ok(started)
    }

    /// `message` as the person would write it to a session of its agent's open elsewhere, which
    /// shows it as theirs: what the thread is on, which is at `line` now if it is on one, then what has been said in it since the agent
    /// last wrote, and `message`'s own words. `threads` are every thread, for a message about the
    /// whole target.
    fn conversation_text(
        &self,
        message: &Message,
        line: Option<u32>,
        threads: &str,
    ) -> Res<String> {
        let words = without_mentions(&message.body);
        let Some(id) = &message.thread else {
            return Ok(format!("{words}\n{threads}"));
        };
        let stored = self.read()?;
        let thread =
            stored.threads.iter().find(|t| t.id == *id).ok_or_else(|| {
                Error::Threads(format!("Couldn't send the message: no thread {id}"))
            })?;
        let anchor = &thread.anchor;
        let commit = commit_of(thread).map(|oid| oid[..oid.len().min(7)].to_owned());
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
                format!("{}:{lines}{removed}", anchor.path)
            }
            (Subject::File, _) => anchor.path.clone(),
            (Subject::Commit, Some(commit)) => format!("commit {commit}"),
            (Subject::PrBody, _) => "the PR's description".to_owned(),
            (Subject::Walkthrough, _) => "the walkthrough".to_owned(),
            (Subject::Review | Subject::Commit, _) => self.about.name().to_owned(),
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
            out += &format!("\n{says}{}\n", without_mentions(&comment.body));
        }
        if words != RESPOND {
            out += &format!("\n{words}\n");
        }
        Ok(out)
    }

    /// Refuse, before `comment` is written in `thread`, or in a new thread, if asking an agent to
    /// respond to it would be refused (see [`Messages::recipients`]).
    pub fn check_can_ask(&self, comment: &str, thread: Option<&str>) -> Res<()> {
        self.recipients(
            &respond_to_thread_message(comment),
            thread,
            &BTreeMap::new(),
        )?;
        Ok(())
    }

    /// Send an agent a message asking it to respond to `thread_id`, whose latest comment is
    /// `comment`, as saving a comment with a message does in delta tui. The message waits for
    /// `threads listen`: `send-message-command` is not run, and no agent started.
    pub fn ask_to_respond(
        &self,
        thread_id: &str,
        comment: &str,
        version: Option<Version>,
    ) -> Res<()> {
        let body = respond_to_thread_message(comment);
        let route = Route::Agents(self.recipients(&body, Some(thread_id), &BTreeMap::new())?);
        self.send(&body, Some(thread_id), version, None, route, None, || {
            unreachable!("no command is run")
        })?;
        Ok(())
    }

    /// `message` as `delta tui threads listen` prints it (see [`About::message_markdown`]).
    pub fn message_markdown(&self, message: &Message, threads: &str) -> String {
        self.about
            .message_markdown(message, threads, Answer::Commands)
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

    /// Whom a message `body`, about `thread` if given, is for: the agents it mentions; or else the
    /// agent in the thread, if delta tui started it; or else the only agent connected, or if none
    /// is, the only one of `agents`, those delta tui can start, by name; or else, of several, the
    /// one that last wrote in the thread or was last sent a message about it. With none to be had,
    /// it is for whichever listens first. One that several connected could answer is refused; which
    /// of several to start is for the person to say.
    pub fn recipients(
        &self,
        body: &str,
        thread: Option<&str>,
        agents: &BTreeMap<String, String>,
    ) -> Res<Vec<Recipient>> {
        let stored = self.read()?;
        let comments: Vec<&StoredComment> = stored
            .threads
            .iter()
            .filter(|t| Some(t.id.as_str()) == thread)
            .flat_map(|t| t.comments.iter().rev())
            .filter(|c| c.agent.is_some())
            .collect();
        // The session in the thread that delta tui started for the agent `name`.
        let session = |name: &str| {
            let last = comments.iter().find(|c| c.agent.as_deref() == Some(name))?;
            Session::of_comment(last.session.as_deref()?)
        };
        let listeners = self.listeners()?;
        let recipient = |name: Option<String>| {
            let Some(name) = name else {
                return Recipient::Listener(None);
            };
            let session = session(&name);
            let listening = listeners.iter().any(|l| l.agent.as_ref() == Some(&name));
            match agents.get(&name) {
                Some(command) if session.is_some() || !listening => Recipient::Started {
                    command: command.clone(),
                    session,
                    name,
                },
                _ => Recipient::Listener(Some(name)),
            }
        };
        let mentioned = mentioned(body)?;
        if mentioned.iter().any(Option::is_some) {
            return Ok(mentioned.into_iter().map(recipient).collect());
        }
        let wrote = comments.first().and_then(|c| c.agent.clone());
        if let Some(name) = &wrote
            && agents.contains_key(name)
            && session(name).is_some()
        {
            return Ok(vec![recipient(wrote)]);
        }
        // Not those working that delta tui can start: it starts them again, for another thread.
        let mut names: Vec<Option<String>> = vec![];
        for agent in self.connected_to(&stored)? {
            let startable = agent
                .name
                .as_ref()
                .is_some_and(|name| agents.contains_key(name));
            if !names.contains(&agent.name) && (agent.listening || !startable) {
                names.push(agent.name);
            }
        }
        let to_start = names.is_empty();
        if to_start {
            names = agents.keys().cloned().map(Some).collect();
        }
        if names.len() < 2 {
            return Ok(vec![recipient(names.pop().flatten())]);
        }
        let sent = stored
            .messages
            .iter()
            .rev()
            .filter(|m| thread.is_some() && m.thread.as_deref() == thread)
            .find_map(|m| m.to.clone());
        if let Some(name) = [wrote, sent]
            .into_iter()
            .find(|name| name.is_some() && names.contains(name))
        {
            return Ok(vec![recipient(name)]);
        }
        if to_start {
            return Ok(vec![Recipient::OneOf(agents.clone())]);
        }
        Err(which_agent(
            names.iter().map(|name| name.as_deref().unwrap_or(UNNAMED)),
        ))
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

    /// Record `agent`'s progress, written to `send-message-command`'s output, in the thread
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

    /// Record `agent`'s reply, written to `send-message-command`'s output, in the thread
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

    /// Record `event`, from the command or agent started for `started`, a message sent from here:
    /// the agent's progress and reply in the message's thread, or on the message about the whole
    /// target, and the message done once the command exits. Plain output from a command that
    /// succeeds without writing a reply is its reply. One that fails without writing anything
    /// leaves no message.
    pub fn record(&self, started: &mut StartedMessage, event: MessageStreamEvent) -> Recorded {
        let session = started.session.clone();
        let session = session.as_deref();
        let id = started.message_id.as_str();
        let thread = started.thread_id.as_deref();
        let default_agent = started.agent.as_deref().unwrap_or("agent");
        let mut recorded = Recorded::default();
        let stored = match event {
            MessageStreamEvent::Session(id) => {
                started.session = Some(acp::recorded(&id));
                Ok(())
            }
            MessageStreamEvent::Progress { body, agent } => {
                started.wrote = true;
                let agent = agent.as_deref().unwrap_or(default_agent);
                self.record_progress(thread, &body, agent, session)
            }
            MessageStreamEvent::Reply { body, agent } => match thread {
                Some(thread) => {
                    started.wrote = true;
                    started.replied = true;
                    let agent = agent.as_deref().unwrap_or(default_agent);
                    self.record_reply(thread, &body, agent, session, id)
                }
                None if started.by_delta => {
                    started.wrote = true;
                    started.replied = true;
                    self.record_answer(id, &body, default_agent)
                }
                None => Ok(()),
            },
            MessageStreamEvent::Exited {
                failed,
                plain_stdout,
            } => {
                recorded.exited = true;
                if started.spawned.cancelled.load(Ordering::SeqCst) {
                    recorded.cancelled = true;
                    // What an agent delta tui started had said stays, as its session is kept with
                    // it, for the next message to continue.
                    self.finish(id, thread, !started.by_delta)
                } else if let Some(why) = failed {
                    recorded.errors.push(Error::Threads(why));
                    if started.wrote {
                        self.finish(id, thread, false)
                    } else {
                        self.discard(id)
                    }
                } else if let Some(thread) = thread
                    && !started.replied
                    && !plain_stdout.trim().is_empty()
                {
                    self.record_reply(thread, plain_stdout.trim(), default_agent, session, id)
                } else {
                    Ok(())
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

    /// Stop the agent started for `started` as delta tui quits, leaving what it had said. A
    /// `send-message-command` is left to finish.
    pub fn stop(&self, started: &StartedMessage) -> Res<()> {
        if !started.by_delta {
            return Ok(());
        }
        started.spawned.cancel();
        self.finish(&started.message_id, started.thread_id.as_deref(), false)
    }

    /// Mark the message `message_id` done, removing the agent's unfinished comment in the thread
    /// `thread_id` if `remove_unfinished`.
    fn finish(
        &self,
        message_id: &str,
        thread_id: Option<&str>,
        remove_unfinished: bool,
    ) -> Res<()> {
        let now = chrono::Local::now().fixed_offset();
        self.update(|stored| {
            if let Some(m) = stored.messages.iter_mut().find(|m| m.id == message_id) {
                m.done_at = Some(now);
            }
            if remove_unfinished
                && let Some(id) = thread_id
                && let Some(thread) = stored.threads.iter_mut().find(|t| t.id == id)
            {
                thread.comments.retain(|c| !c.unfinished);
            }
        })
    }

    /// Remove the message `message_id`, as when `send-message-command` fails before writing
    /// anything.
    fn discard(&self, message_id: &str) -> Res<()> {
        self.update(|stored| stored.messages.retain(|m| m.id != message_id))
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

/// The message asking an agent to respond to a thread whose latest comment is `comment`: to the
/// agents the comment mentions, or else to any agent.
pub(crate) fn respond_to_thread_message(comment: &str) -> String {
    let mentions = parse_mentions(comment);
    if mentions.is_empty() {
        return RESPOND.to_owned();
    }
    let prefix = mentions
        .iter()
        .map(|m| format!("@{m}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!("{prefix} {RESPOND}")
}

/// What a message asks when it says nothing more than the comments in its thread do.
pub(crate) const RESPOND: &str = "Please respond to this thread";

/// `text` without the mentions it starts with, which say whom it is for.
fn without_mentions(text: &str) -> &str {
    let mut end = 0;
    for (start, after, _) in mention_spans(text) {
        if !text[end..start].trim().is_empty() {
            break;
        }
        end = after;
    }
    text[end..].trim()
}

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

/// Extract unique `@<name>` agent mentions from `text`, preserving order.
/// A mention starts with `@` at the beginning of `text` or after whitespace, followed by one or
/// more ASCII alphanumeric, `_`, or `-` characters.
pub(crate) fn parse_mentions(text: &str) -> Vec<String> {
    let mut mentions = Vec::new();
    for (_, _, name) in mention_spans(text) {
        if !mentions.iter().any(|m: &String| m == name) {
            mentions.push(name.to_owned());
        }
    }
    mentions
}

fn mention_spans(text: &str) -> Vec<(usize, usize, &str)> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let at_word_start = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if at_word_start && bytes[i] == b'@' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-')
            {
                end += 1;
            }
            if end > start {
                spans.push((i, end, &text[start..end]));
            }
            i = end;
        } else {
            i += 1;
        }
    }
    spans
}

/// The agents a message `body` mentions: `vec![None]` when it mentions none, a single `Some(name)` when one
/// agent is mentioned anywhere, or one `Some(name)` per unique mention when multiple agents are
/// mentioned — which is permitted only if every mention is at the beginning of `body`.
fn mentioned(body: &str) -> Res<Vec<Option<String>>> {
    let spans = mention_spans(body);
    let mut unique = Vec::new();
    for (_, _, name) in &spans {
        if !unique.iter().any(|m: &String| m == name) {
            unique.push((*name).to_owned());
        }
    }
    if unique.is_empty() {
        return Ok(vec![None]);
    }
    if unique.len() > 1 {
        let bytes = body.as_bytes();
        let mut cursor = 0;
        for (start, end, _) in &spans {
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if *start != cursor {
                return Err(Error::Threads(
                    "Couldn't send the message: delta sends a copy of the whole message to every \
                     mentioned agent; to send to multiple agents, mention them all at the \
                     beginning of the message"
                        .to_owned(),
                ));
            }
            cursor = *end;
        }
    }
    Ok(unique.into_iter().map(Some).collect())
}

/// Whether a message for `to` is for a listener with `--agent` `agent`.
fn message_matches_listener(to: Option<&str>, agent: Option<&str>) -> bool {
    match to {
        None => true,
        Some(target) => agent.unwrap_or(UNNAMED) == target,
    }
}

/// Metadata passed to `send-message-command` via `DELTA_*` environment variables.
struct SendMessageContext<'a> {
    pub branch: Option<&'a str>,
    pub agent: Option<&'a str>,
    pub commit: Option<&'a str>,
    pub thread: Option<&'a str>,
    pub target: &'a str,
}

/// How a message is sent.
pub(crate) enum Route {
    /// With `send-message-command`.
    Command(String),
    Agents(Vec<Recipient>),
}

/// An agent a message is for.
#[derive(Clone, Debug)]
pub(crate) enum Recipient {
    /// The agent that listens for it: the one of this name, or whichever listens first.
    Listener(Option<String>),
    /// An agent delta tui starts, with `command`, in `session`: none until the person has said
    /// which, as they are asked when the thread has none.
    Started {
        name: String,
        command: String,
        session: Option<Session>,
    },
    /// Whichever of these agents, by name with their commands, the person starts.
    OneOf(BTreeMap<String, String>),
}

/// The error for a message that could be for any of the agents `names`.
pub(crate) fn which_agent<'a>(names: impl IntoIterator<Item = &'a str>) -> Error {
    let mentions: Vec<String> = names.into_iter().map(|name| format!("@{name}")).collect();
    let (last, rest) = mentions.split_last().expect("there are several");
    Error::Threads(format!(
        "Couldn't send: start the message with {} or {last}, as several agents could answer it",
        rest.join(", ")
    ))
}

/// What is started for a copy of a message.
enum Run {
    Command(String),
    Agent(String, Session),
}

/// How an agent is told to answer a message.
enum Answer {
    /// With delta tui's commands, as an agent that listens does.
    Commands,
    /// About a thread, by what it says, which is read as it runs. `session` is the session of an
    /// agent delta tui started, as its comments record it.
    InBand { session: Option<String> },
}

/// An event from a running `send-message-command`, or an agent delta tui started.
pub(crate) enum MessageStreamEvent {
    /// The id of the agent's session.
    Session(String),
    Progress {
        body: String,
        agent: Option<String>,
    },
    Reply {
        body: String,
        agent: Option<String>,
    },
    Exited {
        /// What to tell the person, if it failed.
        failed: Option<String>,
        plain_stdout: String,
    },
}

/// A running `send-message-command`, or agent delta tui started.
pub(crate) struct SpawnedMessageCommand {
    pub pid: u32,
    pub cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub events: std::sync::mpsc::Receiver<MessageStreamEvent>,
}

impl SpawnedMessageCommand {
    /// Ask the running command to stop by sending `SIGTERM` to its process group.
    pub(crate) fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        #[cfg(unix)]
        unsafe {
            // Send SIGTERM to the command's process group so both `sh` and any child receive it.
            libc::kill(-(self.pid as libc::pid_t), libc::SIGTERM);
        }
    }
}

/// A message whose `send-message-command` has been spawned and is running asynchronously.
pub(crate) struct StartedMessage {
    pub message_id: String,
    pub thread_id: Option<String>,
    pub agent: Option<String>,
    pub spawned: SpawnedMessageCommand,
    /// The session of an agent delta tui started, once known, as comments record it.
    pub session: Option<String>,
    /// Whether the message is to a session delta tui knows, rather than sent with
    /// `send-message-command`.
    pub by_delta: bool,
    /// Whether the command has written progress or a reply.
    wrote: bool,
    /// Whether it has written a reply.
    pub replied: bool,
}

/// What [`Messages::record`] made of an event from a running `send-message-command`.
#[derive(Default)]
pub(crate) struct Recorded {
    /// Whether the command has exited.
    pub exited: bool,
    /// Whether it exited because it was cancelled.
    pub cancelled: bool,
    /// What went wrong: the command failing, or what it wrote not being stored.
    pub errors: Vec<Error>,
}

/// Parse one stdout line from `send-message-command` as a JSONL progress/reply event, if it is one.
fn parse_stream_line(line: &str) -> Option<MessageStreamEvent> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let obj = val.as_object()?;
    let kind = obj.get("type")?.as_str()?;
    let body = obj.get("body")?.as_str()?.to_owned();
    let agent = obj
        .get("agent")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    match kind {
        "progress" => Some(MessageStreamEvent::Progress { body, agent }),
        "reply" => Some(MessageStreamEvent::Reply { body, agent }),
        _ => None,
    }
}

/// The setting whose command sends to a session open elsewhere.
const LIVE_SETTING: &str = "live-session-command";

/// Format an error from a failed command, the setting `setting`'s.
fn message_command_error(setting: &str, status: std::process::ExitStatus, stderr: &str) -> String {
    let why = match stderr.trim() {
        "" => format!("failed ({status})"),
        // It speaks for the session, which is all the person knows of.
        stderr if setting == LIVE_SETTING => {
            return format!("Couldn't send the message: {stderr}");
        }
        stderr => format!("failed: {stderr}"),
    };
    format!("Couldn't send the message: {setting} {why}")
}

/// Spawn `command`, the setting `setting`'s, in `dir`, with `DELTA_BRANCH`, `DELTA_AGENT`,
/// `DELTA_COMMIT`, `DELTA_THREAD`, and `DELTA_TARGET` set in the environment and `message` written
/// to stdin. Returns a handle streaming stdout events and completion on a background thread.
fn spawn_message_command(
    setting: &'static str,
    dir: &Path,
    ctx: &SendMessageContext<'_>,
    command: &str,
    message: &str,
) -> Res<SpawnedMessageCommand> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Command, Stdio};
    let failed =
        |why: String| Error::Threads(format!("Couldn't send the message: {setting} {why}"));
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(command)
        .current_dir(dir)
        .env("DELTA_BRANCH", ctx.branch.unwrap_or(""))
        .env("DELTA_AGENT", ctx.agent.unwrap_or(""))
        .env("DELTA_COMMIT", ctx.commit.unwrap_or(""))
        .env("DELTA_THREAD", ctx.thread.unwrap_or(""))
        .env("DELTA_TARGET", ctx.target)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| failed(format!("couldn't be run: {e}")))?;
    let pid = child.id();
    let mut stdin = child.stdin.take().expect("stdin is piped");
    // A command that doesn't read its stdin closes it.
    match stdin.write_all(message.as_bytes()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed(format!("couldn't be given the message: {e}")));
        }
        _ => drop(stdin),
    }
    let stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let (tx, rx) = std::sync::mpsc::channel();
    let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    std::thread::spawn(move || {
        let stderr_thread = std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = stderr.read_to_string(&mut buf);
            buf
        });
        let mut plain_stdout = String::new();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(event) = parse_stream_line(&line) {
                let _ = tx.send(event);
            } else {
                if !plain_stdout.is_empty() {
                    plain_stdout.push('\n');
                }
                plain_stdout.push_str(&line);
            }
        }
        let stderr_text = stderr_thread.join().unwrap_or_default();
        if let Ok(status) = child.wait() {
            let _ = tx.send(MessageStreamEvent::Exited {
                failed: (!status.success())
                    .then(|| message_command_error(setting, status, &stderr_text)),
                plain_stdout,
            });
        }
    });
    Ok(SpawnedMessageCommand {
        pid,
        cancelled,
        events: rx,
    })
}
