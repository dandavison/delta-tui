//! Line-anchored comment threads on workspace files and PRs: threads under the lines they are on,
//! an inline comment editor, `@` messaging to agents, and optional PR state layered on top.

pub(crate) mod acp;
pub(crate) mod agents;
pub(crate) mod db;
pub(crate) mod messages;
pub(crate) mod send;
pub(crate) mod session_names;
pub(crate) mod sessions;
pub(crate) mod store;
pub(crate) mod workspace;

use crate::pr::{PrState, PrView, local, remote};
use crate::screen::threads::CommentOptions;
use crate::text_area::TextArea;
use crate::{Res, git::diff::Diff, gitu_diff::Status};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

/// Cached rendered markdown lines keyed by `(hash(features, text), width)`, where `features` are
/// those the markdown renderer renders with. `g r` clears it, as the user's config may have changed.
pub(crate) type MarkdownCache =
    HashMap<(u64, usize), Result<Vec<crate::diff_renderer::ParsedLine>, String>>;

/// A comment just written: what to tell the user, and the thread and comment it is.
#[derive(Debug)]
pub(crate) struct Written {
    pub status: String,
    pub thread: String,
    pub comment: String,
}

/// Whose threads a screen shows.
pub(crate) enum ThreadsOf {
    /// The workspace's: on its files, its uncommitted changes and its commits.
    Workspace(Box<workspace::WorkspaceThreads>),
    /// A review's, with the rest of the review its screen shows.
    Review(Box<PrState>),
}

impl ThreadsOf {
    /// The threads: a review's placed in the commits its screen shows.
    fn threads(&self) -> Res<Vec<Thread>> {
        match self {
            Self::Workspace(ws) => ws.threads(),
            Self::Review(pr) => match pr.version.get() {
                Some(version) => pr.local.threads_at(&version),
                None => pr.local.threads(),
            },
        }
    }

    /// The messages to agents about the threads.
    pub fn messages(&self) -> &messages::Messages {
        match self {
            Self::Workspace(ws) => ws.messages(),
            Self::Review(pr) => pr.local.messages(),
        }
    }

    /// The threads, or only the thread `only`, as markdown, as a message to an agent quotes
    /// them: a review's as in `version`.
    pub fn threads_markdown(
        &self,
        version: Option<local::Version>,
        only: Option<&str>,
    ) -> Res<String> {
        match self {
            Self::Workspace(ws) => ws.threads_markdown(only),
            Self::Review(pr) => pr.local.threads_markdown(version, only),
        }
    }

    /// Change what the comment `comment_id`, in the thread `thread_id`, says to `body`,
    /// returning what to tell the user.
    pub fn edit_comment(
        &self,
        thread_id: &str,
        comment_id: &str,
        body: &str,
        consent: remote::Consent,
    ) -> Res<&'static str> {
        match self {
            Self::Workspace(ws) => {
                ws.edit(comment_id, body)?;
                Ok("Comment updated")
            }
            Self::Review(pr) => pr.local.edit_comment(thread_id, comment_id, body, consent),
        }
    }

    /// Delete the comment `comment_id`, in the thread `thread_id`, and the thread with it if it
    /// was the thread's only comment, returning what to tell the user.
    pub fn delete_comment(
        &self,
        thread_id: &str,
        comment_id: &str,
        consent: remote::Consent,
    ) -> Res<&'static str> {
        match self {
            Self::Workspace(ws) => {
                ws.delete(comment_id)?;
                Ok("Comment deleted")
            }
            Self::Review(pr) => pr.local.delete_comment(thread_id, comment_id, consent),
        }
    }

    /// What deleting the comment `comment_id`, in the thread `thread_id`, would delete, or why
    /// it can't be deleted.
    pub fn deletion(&self, thread_id: &str, comment_id: &str) -> Res<Deletion> {
        match self {
            Self::Workspace(ws) => ws.deletion(thread_id, comment_id),
            Self::Review(pr) => pr.local.deletion(thread_id, comment_id),
        }
    }

    /// Delete the thread `thread_id` with all its comments, which [`ThreadsOf::deletion`]
    /// allows.
    pub fn delete_thread(&self, thread_id: &str) -> Res<()> {
        match self {
            Self::Workspace(ws) => ws.delete_thread(thread_id),
            Self::Review(pr) => pr.local.delete_thread(thread_id),
        }
    }
}

/// What deleting a comment would delete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Deletion {
    /// The comment alone, or its thread if it is the thread's only comment.
    Comment,
    /// The comment's whole thread, of `comments` comments.
    Thread { comments: usize },
}

/// The side of a diff a line is on: the old file's (for a removed line) or the new file's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Side {
    Old,
    New,
}

/// What a thread is on: a line, a whole file, the whole review/workspace, a walkthrough
/// chapter/step, the PR description, or a commit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Subject {
    #[default]
    Line,
    File,
    Review,
    Walkthrough,
    PrBody,
    Commit,
}

/// Canonical `Thread::path` key for a walkthrough chapter overview (`step: None`) or step.
pub(crate) fn walkthrough_thread_path(chapter_id: &str, step: Option<usize>) -> String {
    match step {
        Some(i) => format!("{chapter_id}:step:{i}"),
        None => chapter_id.to_owned(),
    }
}

/// Where a new thread goes on GitHub: on a line of a side, or on its whole file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Line(Side, u32),
    File,
}

/// A line-anchored comment thread: its first comment and its replies.
#[derive(Clone, Debug)]
pub(crate) struct Thread {
    /// The thread's id where it was read from: the database, or GitHub.
    pub id: String,
    pub path: String,
    /// The line the thread is on, or `None` for a file-level or outdated thread.
    pub line: Option<(Side, u32)>,
    /// Whether `line` was matched by surrounding context after the anchored line's text changed
    /// (kept in place for display, but not strictly matched for posting to a forge).
    pub anchor_changed: bool,
    /// For a thread on several lines, the first, numbered as `line` is; `line` is the last.
    pub start_line: Option<u32>,
    pub subject: Subject,
    pub resolved: bool,
    /// Whether the thread was on GitHub and has been deleted there, leaving only draft replies.
    pub deleted_on_github: bool,
    /// For a commit-scoped thread (`Subject::Commit`, or a diff-line/file thread created in
    /// `show`/`log -p`), the commit OID it belongs to.
    pub commit: Option<String>,
    /// For a commit-scoped thread, the commit's first-line summary as last recorded.
    pub commit_subject: Option<String>,
    pub comments: Vec<Comment>,
}

impl Thread {
    /// The line the thread is strictly anchored to (exact text match), as required for posting to
    /// a forge. Returns `None` if the line is gone or only matched fuzzily (`anchor_changed`).
    pub fn exact_line(&self) -> Option<(Side, u32)> {
        (!self.anchor_changed).then_some(self.line).flatten()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Comment {
    /// The comment's id where it was read from: the database, or GitHub.
    pub id: String,
    /// The author's login: "ghost" for a GitHub account since deleted, as GitHub shows it.
    pub author: String,
    /// The name of the agent that wrote it as its author, if one did.
    pub agent: Option<String>,
    /// Where the agent that wrote it runs, as it said, for a command's `{agent-session}`.
    pub session: Option<String>,
    pub body: String,
    /// The comment's page on GitHub, if it is on GitHub.
    pub url: Option<String>,
    pub created_at: chrono::DateTime<chrono::FixedOffset>,
    /// Whether the comment is in a PR draft review.
    pub draft: bool,
    /// Whether the comment is local-only (never synced to GitHub; always true for workspace files).
    pub local_only: bool,
    /// Whether it is an agent's unfinished progress comment, which its reply replaces.
    pub unfinished: bool,
    /// The reactions to it on GitHub, one for each emoji.
    pub reactions: Vec<Reaction>,
    /// Whether the comment is in the user's pending review on GitHub.
    pub pending: bool,
    /// Whether the comment is in a submitted review on GitHub.
    pub submitted: bool,
    /// Whether the user can edit this comment.
    pub editable: bool,
}

/// The people who reacted to a comment on GitHub with one emoji.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Reaction {
    pub emoji: String,
    /// Who reacted, as many as GitHub gave.
    pub people: Vec<Reactor>,
    /// How many reacted, which may be more than `people` has.
    pub count: usize,
}

/// Someone who reacted to a comment, and their page on GitHub.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Reactor {
    pub login: String,
    pub url: String,
}

/// What agents are doing about a thread, from the messages about it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AgentWork {
    /// A message about the thread, sent at `since`, waits for an agent to be given it.
    Waiting {
        since: chrono::DateTime<chrono::FixedOffset>,
    },
    /// An agent was given a message about the thread at `since`, and has not replied in it. It
    /// last showed that it is working at `active`: when it was given the message, or when it last
    /// wrote its progress in the thread, which `progress` is.
    Working {
        since: chrono::DateTime<chrono::FixedOffset>,
        active: chrono::DateTime<chrono::FixedOffset>,
        progress: Option<String>,
    },
}

/// What agents are doing about `thread`, from the messages in `working`. A message about the whole
/// PR or workspace is about each unresolved thread whose last comment, other than an agent's
/// unfinished one, is the person's, and was there when an agent took the message. A message stops
/// counting once an agent it could be for (the one it is addressed to, or any agent if it is
/// addressed to none) comments in the thread after it, other than with its progress: an agent's
/// reply marks the messages it was given done, but a message can also be answered without having
/// been given, or before replies marked messages done. Working on a message counts for more than
/// one waiting: a message sent while an agent works waits for it to listen again.
pub(crate) fn agent_work(thread: &Thread, working: &[Working]) -> Option<AgentWork> {
    let open = open_messages(thread, working);
    let (given, waiting): (Vec<&Working>, Vec<&Working>) = open.partition(|m| m.delivered);
    if let Some(latest) = given.into_iter().max_by_key(|m| m.since) {
        let progress = progress_on(thread, latest);
        return Some(AgentWork::Working {
            since: latest.since,
            active: progress.map_or(latest.since, |c| c.created_at),
            progress: progress.map(|c| c.body.clone()),
        });
    }
    waiting
        .into_iter()
        .min_by_key(|m| m.since)
        .map(|m| AgentWork::Waiting { since: m.since })
}

/// The messages in `working` that are about `thread` and not answered in it, as [`agent_work`]
/// says.
fn open_messages<'a>(
    thread: &'a Thread,
    working: &'a [Working],
) -> impl Iterator<Item = &'a Working> {
    working.iter().filter(|m| {
        let about = match &m.thread {
            Some(id) => *id == thread.id,
            None => {
                !thread.resolved
                    && thread
                        .comments
                        .iter()
                        .rfind(|c| !c.unfinished)
                        .is_some_and(|c| {
                            // An agent is given the comments there are when it takes the message.
                            c.editable
                                && c.agent.is_none()
                                && (!m.delivered || c.created_at <= m.since)
                        })
            }
        };
        let answered = thread
            .comments
            .iter()
            .any(|c| for_message(c, m) && !c.unfinished && c.created_at > m.since);
        about && !answered
    })
}

/// The latest progress in `thread` on `message`, which an agent has taken.
fn progress_on<'a>(thread: &'a Thread, message: &Working) -> Option<&'a Comment> {
    thread
        .comments
        .iter()
        .filter(|c| for_message(c, message) && c.unfinished && c.created_at >= message.since)
        .max_by_key(|c| c.created_at)
}

/// What the top of `thread` says at `now` of each agent with a message about it, from the messages
/// in `working`: that the agent has not taken it, is working, or when it was last seen. With no
/// message open, the agent that last wrote in it, if that is listening.
pub(crate) fn agent_notes(
    thread: &Thread,
    working: &[Working],
    connected: &[agents::Connected],
    now: chrono::DateTime<chrono::FixedOffset>,
) -> Vec<String> {
    let mut open: Vec<&Working> = open_messages(thread, working).collect();
    // Each agent once: with the message it took last, or else one it has not taken.
    open.sort_by_key(|m| (std::cmp::Reverse(m.delivered), std::cmp::Reverse(m.since)));
    let mut seen: Vec<&Option<String>> = vec![];
    let mut notes = vec![];
    for message in open {
        if seen.contains(&&message.to) {
            continue;
        }
        seen.push(&message.to);
        let name = message.to.as_deref();
        notes.push(if message.delivered {
            let name = name.unwrap_or(agents::UNNAMED);
            let active =
                progress_on(thread, message).map_or(message.since, |comment| comment.created_at);
            let doing = if now - active < agents::SEEN_FOR {
                "working".to_owned()
            } else {
                let ago = chrono_humanize::HumanTime::from(active - now);
                format!("last seen {ago}")
            };
            format!("{name}: {doing}")
        } else if let Some(name) = name {
            format!("{name}: waiting")
        } else if connected.iter().any(|agent| agent.listening) {
            "waiting".to_owned()
        } else {
            "no agent connected".to_owned()
        });
    }
    if notes.is_empty()
        && !thread.resolved
        && let Some(name) = thread.comments.iter().rev().find_map(|c| c.agent.as_ref())
        && connected
            .iter()
            .any(|agent| agent.listening && agent.name.as_ref() == Some(name))
    {
        notes.push(format!("{name}: listening"));
    }
    notes
}

/// What the session the comment at `at` of `thread` is from is called, and where it was started, if
/// the agent's comment before it is not from the same one.
pub(crate) fn session_note(thread: &Thread, at: usize) -> Option<String> {
    let comment = &thread.comments[at];
    let agent = comment.agent.as_deref()?;
    let id = |comment: &Comment| {
        comment
            .session
            .as_deref()
            .and_then(acp::id_recorded)
            .map(str::to_owned)
    };
    let before = thread.comments[..at]
        .iter()
        .rev()
        .find(|c| c.agent.is_some());
    if before.is_some_and(|before| id(before) == id(comment)) {
        return None;
    }
    let name = session_names::name(agent, comment.session.as_deref())?;
    Some(format!("{} started in {}", name.title, name.dir))
}

/// Whether `comment` is by an agent the message could be for.
fn for_message(comment: &Comment, message: &Working) -> bool {
    match (&comment.agent, &message.to) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(agent), Some(to)) => agent == to,
    }
}

/// A message an agent is working on (or queued waiting for an agent to pick up).
#[derive(Clone, Debug)]
pub(crate) struct Working {
    /// The thread the message is about, or none for the whole workspace/PR.
    pub thread: Option<String>,
    /// The agent the message is addressed to, or that has taken it: none if any agent may take it,
    /// or one that gave no name has.
    pub to: Option<String>,
    /// When the agent started (`delivered_at`), or when it was queued (`created_at`) if not yet
    /// delivered.
    pub since: chrono::DateTime<chrono::FixedOffset>,
    /// Whether an agent has picked up the message (`listen` printed it, or it
    /// delivered it).
    pub delivered: bool,
    /// Short label for the task (e.g. `"walkthrough"`), if sent from a named prompt or progress
    /// command.
    pub label: Option<String>,
    /// Latest progress line reported by the agent for this task.
    pub progress: Option<String>,
}

/// An agent's answer to a message about the whole workspace/PR, which has no thread to reply in.
#[derive(Clone, Debug)]
pub(crate) struct Answered {
    /// The message's id.
    pub message: String,
    pub agent: Option<String>,
    pub body: String,
    pub at: chrono::DateTime<chrono::FixedOffset>,
}

/// A comment being written, in a box in the file or diff.
pub(crate) struct CommentEditor {
    pub target: EditorTarget,
    pub text: TextArea,
    /// The text the box started with, so `esc` can close without asking when nothing changed.
    pub original: String,
    /// The columns its text was last wrapped to, which moving up and down goes by.
    pub width: usize,
    /// For a reply, where a message sent with it goes, if that is known before it is sent.
    pub to: Option<String>,
    /// The row the box was opened from, which closing it without saving goes back to.
    pub origin: crate::items::ItemId,
}

/// What a comment being written is: a reply to a thread, a new comment on a line or file, or an
/// edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EditorTarget {
    Reply {
        thread_id: String,
    },
    Line {
        path: String,
        line: (Side, u32),
    },
    File {
        path: String,
    },
    Review,
    Walkthrough {
        chapter_id: String,
        step: Option<usize>,
        label: String,
    },
    PrBody {
        line: Option<u32>,
    },
    Commit {
        oid: String,
    },
    CommitLine {
        oid: String,
        path: String,
        line: (Side, u32),
    },
    CommitFile {
        oid: String,
        path: String,
    },
    Edit {
        thread_id: String,
        comment_id: String,
    },
}

/// How many columns a PR file's Viewed checkbox takes before the file's row.
pub(crate) const FILE_PREFIX_WIDTH: u16 = 4;

/// Cached commit-thread resolution for the current screen's on-screen commits, cleared on
/// [`OpenThreads::reread_threads`].
pub(crate) struct CommitResolutionCache {
    pub on_screen_oids: Vec<String>,
    /// Commit thread id -> `(attached_oid, commit_changed)`.
    pub attached: HashMap<String, (String, bool)>,
    /// Commit thread ids that could not be matched to any on-screen commit and whose original
    /// commit is not an ancestor of the log's top commit.
    pub unattached: std::collections::HashSet<String>,
}

/// Line-anchored threads open on a screen (either the workspace's or a review's), with the
/// comment editor and agent pulsing state.
pub(crate) struct OpenThreads {
    pub of: ThreadsOf,
    pub threads: RefCell<Vec<Thread>>,
    /// The messages agents are working on.
    pub working: RefCell<Vec<Working>>,
    /// The agents connected.
    pub connected: RefCell<Vec<agents::Connected>>,
    /// Agents' answers to messages about the whole workspace/PR.
    pub answers: RefCell<Vec<Answered>>,
    /// The messages whose answers have been shown and dismissed with a key.
    pub dismissed_answers: RefCell<std::collections::HashSet<String>>,
    /// The options comments were last drawn with, and the features in force they were asked
    /// with, as `DELTA_FEATURES` gives them; `None` until they are first asked for, and once the
    /// threads are read again, so that a change to delta's config counts.
    pub options: RefCell<Option<(Option<String>, Rc<CommentOptions>)>>,
    /// The comment being written, if one is.
    pub editor: RefCell<Option<CommentEditor>>,
    /// The time to draw at, when a test sets it: otherwise, the current time.
    pub now: std::cell::Cell<Option<chrono::DateTime<chrono::FixedOffset>>>,
    /// Whether a thread was pulsing when last drawn, so that it is drawn again on each tick until
    /// none is.
    pub pulsing: std::cell::Cell<bool>,
    /// Cached markdown-rendered lines for the PR body and comment bodies.
    pub markdown_cache: RefCell<MarkdownCache>,
    /// Cached resolution of `Subject::Commit` threads against the current screen's commits.
    pub commit_resolution: RefCell<Option<CommitResolutionCache>>,
    /// When true (log/show views), only `Subject::Commit` threads are displayed and created.
    pub commits_only: bool,
    /// When true (`git log`), unattached commit threads are displayed at the top of the screen.
    pub show_unattached_commits: bool,
}

impl OpenThreads {
    fn new(of: ThreadsOf, threads: Vec<Thread>) -> Res<Self> {
        Ok(Self {
            threads: RefCell::new(threads),
            working: RefCell::new(of.messages().working()?),
            connected: RefCell::new(of.messages().connected()?),
            answers: RefCell::new(of.messages().answers()?),
            dismissed_answers: RefCell::new(std::collections::HashSet::new()),
            options: RefCell::new(None),
            editor: RefCell::new(None),
            now: std::cell::Cell::new(None),
            pulsing: std::cell::Cell::new(false),
            markdown_cache: RefCell::new(HashMap::new()),
            commit_resolution: RefCell::new(None),
            commits_only: false,
            show_unattached_commits: false,
            of,
        })
    }

    /// Open the workspace's threads.
    pub fn for_workspace(ws: workspace::WorkspaceThreads) -> Res<Self> {
        let threads = ws.threads()?;
        Self::new(ThreadsOf::Workspace(Box::new(ws)), threads)
    }

    /// Open the workspace's threads in commit-only mode (for `git log` / `git show`).
    pub fn for_commits(
        ws: workspace::WorkspaceThreads,
        show_unattached_commits: bool,
    ) -> Res<Self> {
        let mut open = Self::for_workspace(ws)?;
        open.commits_only = true;
        open.show_unattached_commits = show_unattached_commits;
        Ok(open)
    }

    /// Open a review, reading its checkboxes, threads, and review metadata, at `version` if
    /// given (as when `R R` opens a commit row), or else at its branch's commits.
    pub fn for_review(local: local::LocalBackend, version: Option<local::Version>) -> Res<Self> {
        let version = match version {
            Some(version) => version,
            None => local.version()?,
        };
        let threads = local.threads_at(&version)?;
        let pr = PrState::new(local, version, &threads)?;
        Self::new(ThreadsOf::Review(Box::new(pr)), threads)
    }

    /// Whether `thread_id` is currently an unattached commit thread on this screen.
    pub(crate) fn is_unattached_commit(&self, thread_id: &str) -> bool {
        self.commit_resolution
            .borrow()
            .as_ref()
            .is_some_and(|res| res.unattached.contains(thread_id))
    }

    /// Whether `thread_id` is a `Subject::Commit` thread.
    pub(crate) fn is_commit_thread(&self, thread_id: &str) -> bool {
        self.threads
            .borrow()
            .iter()
            .any(|t| t.id == thread_id && t.subject == Subject::Commit)
    }

    /// Whether `(thread_id, comment_id)` is the first comment of a `Subject::Commit` thread.
    pub(crate) fn is_commit_thread_first_comment(&self, thread_id: &str, comment_id: &str) -> bool {
        self.threads.borrow().iter().any(|t| {
            t.id == thread_id
                && t.subject == Subject::Commit
                && t.comments.first().is_some_and(|c| c.id == comment_id)
        })
    }

    /// What agents have done on messages about the whole workspace/PR, to compare before and after
    /// reading the threads again: a change is news to show in the message area.
    pub fn whole_activity(&self) -> String {
        let working: Vec<_> = self
            .working
            .borrow()
            .iter()
            .filter(|m| m.thread.is_none())
            .map(|m| (m.since, m.delivered, m.progress.clone()))
            .collect();
        let answers: Vec<_> = self
            .answers
            .borrow()
            .iter()
            .map(|a| a.message.clone())
            .collect();
        format!("{working:?} {answers:?}")
    }

    /// Dismiss the answers read so far, as the person has pressed a key since they were shown.
    pub fn dismiss_answers(&self) {
        let mut dismissed = self.dismissed_answers.borrow_mut();
        for answer in self.answers.borrow().iter() {
            dismissed.insert(answer.message.clone());
        }
    }

    /// Whether an agent shown as listening no longer is, or this can't be told, which reading the
    /// threads again reports. An agent that is killed as it listens leaves its record, so no
    /// change to a file says so.
    pub fn a_listener_has_gone(&self) -> bool {
        let shown = self
            .connected
            .borrow()
            .iter()
            .filter(|a| a.listening)
            .count();
        shown > 0
            && self
                .of
                .messages()
                .listeners()
                .map_or(true, |listeners| listeners.len() < shown)
    }

    /// The review's state, if these are a review's threads.
    pub(crate) fn pr(&self) -> Option<&PrState> {
        match &self.of {
            ThreadsOf::Workspace(_) => None,
            ThreadsOf::Review(pr) => Some(pr),
        }
    }

    /// The review, if these are a review's threads.
    pub(crate) fn local(&self) -> Option<&local::LocalBackend> {
        self.pr().map(|pr| &pr.local)
    }

    /// The directory the threads are drawn for: comments' settings are read from git config
    /// there, and the images they link to are found from it.
    pub(crate) fn dir(&self) -> &std::path::Path {
        match &self.of {
            ThreadsOf::Workspace(ws) => ws.root(),
            ThreadsOf::Review(pr) => pr.local.workdir(),
        }
    }

    /// The workspace's threads, if these are the workspace's.
    pub(crate) fn workspace(&self) -> Option<&workspace::WorkspaceThreads> {
        match &self.of {
            ThreadsOf::Workspace(ws) => Some(ws),
            ThreadsOf::Review(_) => None,
        }
    }

    /// Read the threads, the messages agents are working on, and (for a PR) the PR's summary and
    /// metadata again.
    pub fn reread_threads(&self) -> Res<()> {
        *self.threads.borrow_mut() = self.of.threads()?;
        *self.working.borrow_mut() = self.of.messages().working()?;
        *self.connected.borrow_mut() = self.of.messages().connected()?;
        *self.answers.borrow_mut() = self.of.messages().answers()?;
        *self.commit_resolution.borrow_mut() = None;
        if let Some(pr) = self.pr() {
            pr.reread(&self.threads.borrow())?;
            if pr.view.get() == PrView::Walkthrough && pr.walkthroughs.borrow().is_empty() {
                pr.view.set(PrView::Full);
            }
        }
        Ok(())
    }

    /// Read a local PR's commits again, as its branch may have moved, have its screen's diff show
    /// them, and read its threads in them, as [`OpenThreads::reread_threads`] does.
    pub fn repin(&self) -> Res<()> {
        if let Some(pr) = self.pr()
            && let Some(old) = pr.version.get()
        {
            let new = pr.local.version()?;
            if new != old {
                let replaced = match &*pr.git.borrow() {
                    Some(git) => git.borrow_mut().replace_arg(&old.range(), &new.range()),
                    None => true,
                };
                pr.version.set(replaced.then_some(new));
            }
        }
        self.reread_threads()
    }

    /// The checkbox drawn before the file at `path` (and optional foreground color): blank when
    /// not a PR.
    pub fn checkbox(
        &self,
        path: &str,
        file_i: usize,
    ) -> (&'static str, Option<crate::style::Color>) {
        match self.pr() {
            Some(pr) => pr.checkbox(path, file_i),
            None => ("    ", None),
        }
    }

    /// The file the thread `thread_id` is on, as last read: none for a thread on no file, such as
    /// one on the whole review.
    pub fn thread_file(&self, thread_id: &str) -> Option<String> {
        self.threads
            .borrow()
            .iter()
            .find(|thread| thread.id == thread_id)
            .filter(|thread| matches!(thread.subject, Subject::Line | Subject::File))
            .map(|thread| thread.path.clone())
    }

    /// The comment `comment_id` in the thread `thread_id`, as last read.
    pub fn comment(&self, thread_id: &str, comment_id: &str) -> Option<Comment> {
        self.threads
            .borrow()
            .iter()
            .find(|thread| thread.id == thread_id)?
            .comments
            .iter()
            .find(|comment| comment.id == comment_id)
            .cloned()
    }

    /// The last session an agent left in the thread `thread_id`, as last read.
    pub fn session(&self, thread_id: &str) -> Option<String> {
        self.threads
            .borrow()
            .iter()
            .find(|thread| thread.id == thread_id)?
            .comments
            .iter()
            .rev()
            .find_map(|comment| comment.session.clone())
    }
}

/// The path a file of `diff` is known by: its new path, or for a deleted file its old one.
pub(crate) fn file_path(diff: &Diff, file_i: usize) -> String {
    let header = &diff.file_diffs[file_i].header;
    let path = match header.status {
        Status::Deleted => &header.old_file,
        _ => &header.new_file,
    };
    path.fmt(&diff.text).into_owned()
}
