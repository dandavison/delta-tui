//! Pull requests: PR-specific state (Viewed checkboxes, draft vs. local-only visibility, GitHub
//! sync, branch standing, checkpoints, and walkthroughs) layered on top of [`crate::threads`].

/// Instructions for an AI agent on reviewing code with a person, which
/// `delta tui --agent-instructions` prints.
pub(crate) const AGENT_INSTRUCTIONS: &str = include_str!("agent_instructions.md");

pub(crate) mod diagram;
pub(crate) mod github;
#[cfg(test)]
pub(crate) mod lifecycle;
pub(crate) mod local;
pub(crate) mod post;
pub(crate) mod remote;
pub(crate) mod standing;
pub(crate) mod walkthrough;

pub(crate) use crate::threads::{
    Comment, CommentEditor, Deletion, EditorTarget, OpenThreads, Place, Reaction, Reactor, Side,
    Subject, Thread, ThreadsOf, Working, Written, file_path, workspace,
};

use crate::Res;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

/// What to tell the user when the PR's `which` commit (`base` or `head`), `oid` of the branch
/// `branch` on GitHub, isn't in the repository.
pub(crate) fn missing_commit(which: &str, oid: &str, branch: &str) -> String {
    format!(
        "The PR's {which} commit {} is not in the repository: fetch {branch} from the PR's \
         repository, and try again",
        &oid[..oid.len().min(7)]
    )
}

/// What to tell the user once a comment is added to their draft review.
pub(crate) const ADDED_TO_DRAFT: &str = "Comment added to your draft review";

/// The Viewed checkbox on each file of a PR. Each reviewer has their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ViewedState {
    Viewed,
    Unviewed,
    /// Marked viewed, but the file has changed since.
    Dismissed,
}

/// The user's pending review on GitHub: only they can see its comments until they submit it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingReview {
    pub comments: usize,
}

/// Which view of a PR is shown on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PrView {
    /// Standard full PR diff (`base...head`).
    #[default]
    Full,
    /// Guided walkthrough view (latest chapter open, past chapters folded above it).
    Walkthrough,
}

/// One emitted walkthrough span (`file_i` in the synthesized walkthrough diff).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WalkthroughSpan {
    pub chapter_id: String,
    pub step_i: usize,
    pub span_i: usize,
    pub path: String,
}

impl WalkthroughSpan {
    pub(crate) fn key(&self) -> String {
        format!("{}:{}:{}", self.chapter_id, self.step_i, self.span_i)
    }
}

/// What a review's screen shows of it besides its threads.
pub(crate) struct PrState {
    pub local: local::LocalBackend,
    pub viewed: RefCell<HashMap<String, ViewedState>>,
    /// Locally ticked walkthrough span keys (`<chapter_id>:<step_i>:<span_i>`).
    pub walkthrough_viewed: RefCell<HashSet<String>>,
    /// Mapping from synthesized walkthrough `file_i` to its chapter/step/span/path.
    pub walkthrough_spans: RefCell<Vec<WalkthroughSpan>>,
    pub pending_review: RefCell<Option<PendingReview>>,
    /// How the branch stands against GitHub's PR, when it isn't where GitHub has it, and what to
    /// do about it, as the row above the diff says it.
    pub out_of_step: RefCell<Option<String>>,
    /// The ids of the threads on lines GitHub can't take a comment on.
    pub unpushable: RefCell<HashSet<String>>,
    /// The PR in one line, as the top of its screen shows it.
    pub summary: RefCell<local::PrSummary>,
    /// Whether GitHub is being asked for the PR, whose answer is drawn when it arrives.
    pub asking: std::cell::Cell<bool>,
    /// Whether the local branch's commit matched its remote tracking ref when last checked.
    pub pushed: std::cell::Cell<bool>,
    /// For a local PR, the commits its diff on screen is of, as last read, which its threads are
    /// placed in; none once the diff's range is changed with `:`, as it is then not the PR's.
    pub version: std::cell::Cell<Option<local::Version>>,
    /// The git command the PR's screen shows its diff with, whose range [`OpenThreads::repin`]
    /// keeps at `version`.
    pub git: RefCell<Option<Rc<RefCell<crate::calling_process::GitCommand>>>>,
    /// Which view of the review is currently active.
    pub view: std::cell::Cell<PrView>,
    /// Guided walkthrough chapters attached to this review, oldest first.
    pub walkthroughs: RefCell<Vec<walkthrough::Walkthrough>>,
}

/// The PR in one line, as of `version`: when that is not the branch's own range, as when `R R`
/// opens one commit, the summary counts and shows that range's commits.
fn summary(local: &local::LocalBackend, version: Option<local::Version>) -> Res<local::PrSummary> {
    let mut summary = local.summary()?;
    if let Some(version) = version
        && version != local.version()?
    {
        summary.commits = local.count_commits(version.head, version.merge_base)?;
        summary.range = Some(version);
    }
    Ok(summary)
}

/// How the review's branch stands against GitHub's PR, when it isn't where GitHub has it: what
/// is wrong, that links to GitHub may be on the wrong lines, and a command to fix it where one
/// can do no harm.
fn out_of_step(local: &local::LocalBackend) -> Res<Option<String>> {
    let Some(out_of_step) = local.out_of_step()? else {
        return Ok(None);
    };
    let mut row = format!(
        "{}, so links to GitHub may be on the wrong lines",
        out_of_step.problem()
    );
    if let Some(command) = out_of_step.command() {
        row += &format!(". To fix this: {command}");
    }
    Ok(Some(row))
}

impl PrState {
    pub(crate) fn new(
        local: local::LocalBackend,
        version: local::Version,
        threads: &[Thread],
    ) -> Res<Self> {
        let walkthroughs = local.walkthroughs()?;
        let has_fresh_walkthrough = walkthroughs
            .last()
            .is_some_and(|w| w.to_oid == version.head.to_string());
        let initial_view = if has_fresh_walkthrough {
            PrView::Walkthrough
        } else {
            PrView::Full
        };
        let pushed = local.pushed().ok().flatten().is_some();
        Ok(Self {
            unpushable: RefCell::new(local.unpushable(threads)?),
            viewed: RefCell::new(local.viewed()?),
            walkthrough_viewed: RefCell::new(local.walkthrough_viewed()?),
            walkthrough_spans: RefCell::new(vec![]),
            version: std::cell::Cell::new(Some(version)),
            git: RefCell::new(None),
            pending_review: RefCell::new(local.pending_review()?),
            out_of_step: RefCell::new(out_of_step(&local)?),
            summary: RefCell::new(summary(&local, Some(version))?),
            asking: std::cell::Cell::new(false),
            pushed: std::cell::Cell::new(pushed),
            view: std::cell::Cell::new(initial_view),
            walkthroughs: RefCell::new(walkthroughs),
            local,
        })
    }

    pub(crate) fn reread(&self, threads: &[Thread]) -> Res<()> {
        *self.unpushable.borrow_mut() = self.local.unpushable(threads)?;
        *self.pending_review.borrow_mut() = self.local.pending_review()?;
        *self.out_of_step.borrow_mut() = out_of_step(&self.local)?;
        *self.summary.borrow_mut() = summary(&self.local, self.version.get())?;
        *self.walkthroughs.borrow_mut() = self.local.walkthroughs()?;
        *self.walkthrough_viewed.borrow_mut() = self.local.walkthrough_viewed()?;
        Ok(())
    }

    /// What to give `git diff` for the review's diff: its pinned [`local::Version`], or the
    /// branch's range once that is gone.
    pub fn diff_range(&self) -> Res<String> {
        match self.version.get() {
            Some(version) => Ok(version.range()),
            None => self.local.diff_range(),
        }
    }

    /// The checkbox drawn before the file at `path` (and optional foreground color): blank for a
    /// file the review does not have, such as one changed by a commit not pushed.
    ///
    /// In walkthrough view, per-span checkboxes are local-only (default color) until every span of
    /// that file in the chapter is checked, at which point the file is marked Viewed on GitHub and
    /// all of its checkboxes turn green.
    pub fn checkbox(
        &self,
        path: &str,
        file_i: usize,
    ) -> (&'static str, Option<crate::style::Color>) {
        if self.view.get() == PrView::Walkthrough {
            return match self.viewed.borrow().get(path) {
                None => ("    ", None),
                Some(ViewedState::Viewed) => ("[x] ", Some(crate::style::Color::Green)),
                Some(state) => {
                    let span_checked = self
                        .walkthrough_spans
                        .borrow()
                        .get(file_i)
                        .is_some_and(|s| self.walkthrough_viewed.borrow().contains(&s.key()));
                    if span_checked {
                        ("[x] ", None)
                    } else if *state == ViewedState::Dismissed {
                        ("[~] ", None)
                    } else {
                        ("[ ] ", None)
                    }
                }
            };
        }
        let label = match self.viewed.borrow().get(path) {
            Some(ViewedState::Viewed) => "[x] ",
            Some(ViewedState::Unviewed) => "[ ] ",
            Some(ViewedState::Dismissed) => "[~] ",
            None => "    ",
        };
        (label, None)
    }
}

/// `delta tui threads` and `delta tui pr`, which read and write threads and PRs without starting
/// the TUI.
pub(crate) mod cli {
    use super::{
        Side,
        github::{GitHub, GitHubBackend},
        local::LocalBackend,
        workspace::WorkspaceThreads,
    };
    use crate::threads::messages::{self, Message, Messages};
    use crate::{
        Res,
        cli::{ReviewCommand, ReviewSide, ThreadsCommand},
        error::Error,
    };
    use git2::Repository;
    use std::{
        io::{Read, Write},
        path::PathBuf,
        rc::Rc,
        sync::Arc,
    };

    enum CliTarget {
        Workspace(Box<WorkspaceThreads>),
        Pr(Box<LocalBackend>),
    }

    impl CliTarget {
        /// The messages to agents about the target's threads.
        fn messages(&self) -> &Messages {
            match self {
                CliTarget::Workspace(ws) => ws.messages(),
                CliTarget::Pr(pr) => pr.messages(),
            }
        }

        /// `message` as `threads listen` prints it, with the thread it is about, or every thread,
        /// as it was when the message was sent.
        fn message_markdown(&self, message: &Message) -> Res<String> {
            let only = message.thread.as_deref();
            let threads = match self {
                CliTarget::Workspace(ws) => ws.threads_markdown(only)?,
                CliTarget::Pr(pr) => pr.threads_markdown(message.version, only)?,
            };
            Ok(self.messages().message_markdown(message, &threads))
        }
    }

    /// The threads `threads show <args>` shows, as JSON, with what tests check: each comment's id,
    /// review and author, and each thread's line now.
    #[cfg(test)]
    pub(crate) fn threads_json(
        args: &[&str],
        repo: Option<Repository>,
        github: Arc<dyn GitHub>,
    ) -> Res<serde_json::Value> {
        use clap::Parser;
        let parsed =
            crate::cli::Args::try_parse_from(["gitu", "threads", "show"].iter().chain(args))
                .unwrap_or_else(|e| panic!("{e}"));
        let Some(crate::cli::Commands::Threads {
            command:
                ThreadsCommand::Show {
                    workspace,
                    root,
                    head,
                    base,
                    ..
                },
        }) = parsed.command
        else {
            unreachable!("threads show parses as threads show")
        };
        match resolve_target(
            repo, github, workspace, &root, &head, &base, &None, &None, false,
        )? {
            CliTarget::Workspace(ws) => ws.json(),
            CliTarget::Pr(pr) => pr.json(),
        }
    }

    /// The current branch's PR's walkthrough chapters, as JSON.
    #[cfg(test)]
    pub(crate) fn walkthroughs_json(
        repo: Repository,
        github: Arc<dyn GitHub>,
    ) -> Res<serde_json::Value> {
        let pr = pr_by(repo, github, &None, &None, &None, &None)?;
        Ok(serde_json::to_value(pr.walkthroughs()?).expect("JSON"))
    }

    fn require_repo(repo: Option<Repository>) -> Res<Repository> {
        repo.ok_or_else(|| {
            Error::LocalPr(
                "Not in a git repository: pass --root <dir> to target a directory's threads"
                    .to_owned(),
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_target(
        repo: Option<Repository>,
        github: Arc<dyn GitHub>,
        workspace: bool,
        root: &Option<PathBuf>,
        head: &Option<String>,
        base: &Option<String>,
        agent: &Option<String>,
        session: &Option<String>,
        default_workspace: bool,
    ) -> Res<CliTarget> {
        if let Some(dir) = root {
            let ws = WorkspaceThreads::new(dir.clone(), repo.as_ref())?
                .with_agent(agent.clone(), session.clone());
            return Ok(CliTarget::Workspace(Box::new(ws)));
        }
        if workspace {
            let repo = require_repo(repo)?;
            let ws = WorkspaceThreads::for_repo(&repo)?.with_agent(agent.clone(), session.clone());
            return Ok(CliTarget::Workspace(Box::new(ws)));
        }
        if head.is_some() || base.is_some() || !default_workspace {
            let repo = require_repo(repo)?;
            return Ok(CliTarget::Pr(Box::new(pr_by(
                repo, github, head, base, agent, session,
            )?)));
        }
        let repo = require_repo(repo)?;
        let ws = WorkspaceThreads::for_repo(&repo)?.with_agent(agent.clone(), session.clone());
        Ok(CliTarget::Workspace(Box::new(ws)))
    }

    /// Run `delta tui threads <command>`. Works outside a git repository when `--root <dir>` is
    /// given.
    pub(crate) fn run_threads(
        command: &ThreadsCommand,
        repo: Option<Repository>,
        github: Arc<dyn GitHub>,
        input: &mut impl Read,
        out: &mut impl Write,
    ) -> Res<()> {
        // The session the agent runs in, unless it says where it runs.
        let session = |agent: &Option<String>, given: &Option<String>| {
            given.clone().or_else(|| {
                agent.as_ref()?;
                let id = crate::open_session::of_this_process()?;
                Some(crate::threads::acp::recorded_found(&id))
            })
        };
        match command {
            ThreadsCommand::Comment {
                path,
                pr_body,
                commit,
                line,
                side,
                agent,
                agent_session,
                local,
                draft,
                message,
                workspace,
                root,
                head,
                base,
            } => {
                let body = read_body(input, "comment")?;
                if path.is_none() && !*pr_body && commit.is_none() && line.is_some() {
                    return Err(Error::LocalPr(
                        "Couldn't comment: --line requires --path or --pr-body".to_owned(),
                    ));
                }
                let commit_meta = if let Some(rev) = commit.as_deref() {
                    let repo = repo.as_ref().ok_or_else(|| {
                        Error::Threads(
                            "Couldn't comment on a commit: not in a git repository".to_owned(),
                        )
                    })?;
                    Some(crate::threads::workspace::commit_metadata(repo, rev)?)
                } else {
                    None
                };
                let workspace = *workspace || commit_meta.is_some();
                match resolve_target(
                    repo,
                    github,
                    workspace,
                    root,
                    head,
                    base,
                    agent,
                    &session(agent, agent_session),
                    false,
                )? {
                    CliTarget::Workspace(ws) => {
                        if *draft {
                            return Err(Error::LocalPr(
                                "A comment on a workspace file is always local-only: there is no PR to post it to"
                                    .to_owned(),
                            ));
                        }
                        if matches!(side, ReviewSide::Old) {
                            return Err(Error::LocalPr(
                                "Workspace files have no old side".to_owned(),
                            ));
                        }
                        if *message {
                            ws.messages().listener_for(None)?;
                        }
                        let written = if let Some((oid, patch_id, subject)) = commit_meta {
                            ws.add_commit_comment(&oid, &patch_id, &subject, &body)?
                        } else {
                            match (path.as_deref(), line) {
                                (Some(path), Some(line)) => {
                                    if !ws.has_line(path, *line)? {
                                        return Err(Error::LocalPr(format!(
                                            "Couldn't comment: {path}:{line} is not a line of {path}"
                                        )));
                                    }
                                    ws.start_thread(path, *line, &body)?
                                }
                                (Some(path), None) => ws.add_file_comment(path, &body)?,
                                (None, _) => ws.add_review_comment(&body)?,
                            }
                        };
                        if *message {
                            ws.messages().ask_to_respond(&written.thread, None)?;
                        }
                        Ok(())
                    }
                    CliTarget::Pr(pr) => {
                        let pr = with_bucket(*pr, *local || (*message && !*draft), *draft);
                        if *message {
                            pr.messages().listener_for(None)?;
                        }
                        if *pr_body {
                            if *draft {
                                return Err(Error::LocalPr(
                                    "PR description comments are always local-only: GitHub has no review threads on the PR description"
                                        .to_owned(),
                                ));
                            }
                            if matches!(side, ReviewSide::Old) {
                                return Err(Error::LocalPr(
                                    "PR description has no old side".to_owned(),
                                ));
                            }
                            let written = pr.start_pr_body_thread(*line, &body)?;
                            if *message {
                                pr.messages()
                                    .ask_to_respond(&written.thread, Some(pr.version()?))?;
                            }
                            return Ok(());
                        }
                        let written = match (path.as_deref(), line) {
                            (Some(path), Some(line)) => {
                                let (side, old) = match side {
                                    ReviewSide::New => (Side::New, ""),
                                    ReviewSide::Old => (Side::Old, " (old side)"),
                                };
                                if !pr.in_diff(path, (side, *line))? {
                                    return Err(Error::LocalPr(format!(
                                        "Couldn't comment: {path}:{line}{old} is not in the review's diff"
                                    )));
                                }
                                pr.start_line_thread(path, (side, *line), &body)?
                            }
                            (Some(path), None) => pr.start_file_thread(path, &body)?,
                            (None, _) => {
                                if *draft {
                                    return Err(Error::LocalPr(
                                        "Whole-review comments are local-only: GitHub has no threaded PR-level review comments"
                                            .to_owned(),
                                    ));
                                }
                                pr.start_review_thread(&body)?
                            }
                        };
                        if *message {
                            pr.messages()
                                .ask_to_respond(&written.thread, Some(pr.version()?))?;
                        }
                        Ok(())
                    }
                }
            }
            ThreadsCommand::Reply {
                thread,
                agent,
                agent_session,
                local,
                draft,
                message,
                workspace,
                root,
                head,
                base,
            } => {
                let body = read_body(input, "reply")?;
                let target = resolve_target(
                    repo,
                    github,
                    *workspace,
                    root,
                    head,
                    base,
                    agent,
                    &session(agent, agent_session),
                    false,
                )?;
                let Some(thread) = thread else {
                    if *message {
                        return Err(Error::LocalPr(
                            "--message needs a thread: give the thread's id".to_owned(),
                        ));
                    }
                    if *draft {
                        return Err(Error::LocalPr(
                            "An answer to a message is never posted to GitHub: give a thread's id to reply in the draft review"
                                .to_owned(),
                        ));
                    }
                    return target.messages().answer(&body, agent.as_deref());
                };
                if *message {
                    target.messages().listener_for(Some(thread))?;
                }
                let written = match target {
                    CliTarget::Workspace(ws) => {
                        if *draft {
                            return Err(Error::LocalPr(
                                "A comment on a workspace file is always local-only: there is no PR to post it to"
                                    .to_owned(),
                            ));
                        }
                        let written = ws.add_reply(thread, &body)?;
                        if *message {
                            ws.messages().ask_to_respond(thread, None)?;
                        }
                        written
                    }
                    CliTarget::Pr(pr) => {
                        let pr = with_bucket(*pr, *local || (*message && !*draft), *draft);
                        let written = pr.add_reply(thread, &body)?;
                        if *message {
                            pr.messages().ask_to_respond(thread, Some(pr.version()?))?;
                        }
                        written
                    }
                };
                writeln!(out, "{}", written.comment)
                    .map_err(|e| Error::LocalPr(format!("Couldn't print the reply's id: {e}")))
            }
            ThreadsCommand::Progress {
                thread,
                done,
                agent,
                agent_session,
                workspace,
                root,
                head,
                base,
            } => {
                let target = resolve_target(
                    repo,
                    github,
                    *workspace,
                    root,
                    head,
                    base,
                    agent,
                    &session(agent, agent_session),
                    false,
                )?;
                let messages = target.messages();
                if *done {
                    return messages.finish_whole();
                }
                let body = read_body(input, "progress")?;
                match thread {
                    Some(thread) => messages.progress(
                        thread,
                        &body,
                        agent.as_deref(),
                        session(agent, agent_session).as_deref(),
                    ),
                    None => messages.whole_progress(&body, agent.as_deref()),
                }
            }
            ThreadsCommand::Edit {
                comment,
                publish,
                workspace,
                root,
                head,
                base,
            } => {
                let body = read_body(input, "comment")?;
                match resolve_target(
                    repo, github, *workspace, root, head, base, &None, &None, false,
                )? {
                    CliTarget::Workspace(ws) => ws.edit(comment, &body),
                    CliTarget::Pr(pr) => pr.edit(comment, &body, consent(*publish)),
                }
            }
            ThreadsCommand::Delete {
                comment,
                publish,
                workspace,
                root,
                head,
                base,
            } => match resolve_target(
                repo, github, *workspace, root, head, base, &None, &None, false,
            )? {
                CliTarget::Workspace(ws) => ws.delete(comment),
                CliTarget::Pr(pr) => pr.delete(comment, consent(*publish)),
            },
            ThreadsCommand::Show {
                json,
                workspace,
                root,
                head,
                base,
            } => {
                let target = resolve_target(
                    repo, github, *workspace, root, head, base, &None, &None, false,
                )?;
                let markdown = match (target, json) {
                    (CliTarget::Workspace(ws), false) => ws.markdown()?,
                    (CliTarget::Pr(pr), false) => pr.markdown()?,
                    (CliTarget::Workspace(ws), true) => {
                        let shown = serde_json::to_string_pretty(&ws.shown()?).map_err(|e| {
                            Error::LocalPr(format!("Couldn't print threads as JSON: {e}"))
                        })?;
                        format!("{shown}\n")
                    }
                    (CliTarget::Pr(_), true) => {
                        return Err(Error::LocalPr(
                            "--json is only for workspace threads (--workspace or --root)"
                                .to_owned(),
                        ));
                    }
                };
                out.write_all(markdown.as_bytes())
                    .map_err(|e| Error::LocalPr(format!("Couldn't print threads: {e}")))
            }
            ThreadsCommand::Import {
                path,
                workspace,
                root,
                head,
                base,
            } => {
                let mut raw = String::new();
                input
                    .read_to_string(&mut raw)
                    .map_err(|e| Error::LocalPr(format!("Couldn't read import JSON: {e}")))?;
                let payload: crate::threads::store::ImportPayload = serde_json::from_str(&raw)
                    .map_err(|e| Error::LocalPr(format!("Invalid import JSON: {e}")))?;
                match resolve_target(
                    repo, github, *workspace, root, head, base, &None, &None, true,
                )? {
                    CliTarget::Workspace(ws) => {
                        ws.import(payload, path.as_deref())?;
                    }
                    CliTarget::Pr(pr) => {
                        pr.import(payload, path.as_deref())?;
                    }
                }
                Ok(())
            }
            ThreadsCommand::Listen {
                agent,
                agent_session,
                workspace,
                root,
                head,
                base,
            } => {
                // An agent listens as a session, which the person chooses as they choose others.
                let session = agent_session.clone().or_else(|| {
                    let id = crate::open_session::of_this_process()?;
                    Some(crate::threads::acp::recorded_found(&id))
                });
                let Some(session) = session else {
                    return Err(Error::Threads(
                        "Couldn't listen: delta can't tell which agent session you are. Give its \
                         id with --agent-session"
                            .to_owned(),
                    ));
                };
                let mut _listener = None;
                let targets: Vec<CliTarget> = if let Some(dir) = root {
                    vec![CliTarget::Workspace(Box::new(WorkspaceThreads::new(
                        dir.clone(),
                        repo.as_ref(),
                    )?))]
                } else if *workspace {
                    let repo = require_repo(repo)?;
                    if let Ok(head_branch) = super::local::current_branch(&repo) {
                        _listener = Some(super::local::ListenerGuard::register(
                            repo.commondir(),
                            &head_branch,
                            Some(head_branch.clone()),
                            agent.clone(),
                            Some(session.clone()),
                        )?);
                    }
                    vec![CliTarget::Workspace(Box::new(WorkspaceThreads::for_repo(
                        &repo,
                    )?))]
                } else {
                    let repo = Rc::new(require_repo(repo)?);
                    let pr_target = || {
                        LocalBackend::for_messages(
                            Rc::clone(&repo),
                            Arc::clone(&github),
                            head.clone(),
                            base.clone(),
                        )
                    };
                    if let Ok(head_branch) = head
                        .clone()
                        .map(Ok)
                        .unwrap_or_else(|| super::local::current_branch(&repo))
                    {
                        _listener = Some(super::local::ListenerGuard::register(
                            repo.commondir(),
                            &head_branch,
                            base.clone(),
                            agent.clone(),
                            Some(session.clone()),
                        )?);
                    }
                    if head.is_some() || base.is_some() {
                        vec![CliTarget::Pr(Box::new(pr_target()?))]
                    } else {
                        let ws = CliTarget::Workspace(Box::new(WorkspaceThreads::for_repo(&repo)?));
                        match pr_target() {
                            Ok(pr) => vec![ws, CliTarget::Pr(Box::new(pr))],
                            Err(Error::NoPrToReview(_)) => vec![ws],
                            Err(e) => return Err(e),
                        }
                    }
                };
                let watched: Vec<&Messages> = targets.iter().map(CliTarget::messages).collect();
                let messages = messages::wait(&watched, agent.as_deref())?;
                // Made waiting again if they can't be printed, so that none is lost.
                let printed = messages
                    .iter()
                    .map(|(i, message)| targets[*i].message_markdown(message))
                    .collect::<Res<String>>()
                    .and_then(|printed| {
                        out.write_all(printed.as_bytes()).map_err(|e| {
                            Error::LocalPr(format!("Couldn't print the messages: {e}"))
                        })
                    });
                if let Err(e) = printed {
                    for (i, target) in targets.iter().enumerate() {
                        let taken: Vec<_> = messages
                            .iter()
                            .filter(|(at, _)| *at == i)
                            .map(|(_, message)| message.clone())
                            .collect();
                        target.messages().undeliver(&taken)?;
                    }
                    return Err(e);
                }
                Ok(())
            }
        }
    }

    /// Run `delta tui pr <command>` on the repository `repo`.
    pub(crate) fn run_pr(
        command: &ReviewCommand,
        repo: Repository,
        github: Arc<dyn GitHub>,
        input: &mut impl Read,
        out: &mut impl Write,
    ) -> Res<()> {
        match command {
            ReviewCommand::Sync {
                create_pr,
                head,
                base,
            } => {
                // Sync compares the branch with GitHub itself.
                let pr = local_pr(repo, Arc::clone(&github), head, base)?;
                if !create_pr
                    && github.pr_for_branch(pr.head())?.is_none()
                    && !pr.to_post()?.is_empty()
                {
                    return Err(Error::Gh(format!(
                        "Couldn't post: {} has no GitHub PR. Give --create-pr to create a draft \
                         PR, which everyone who can see the repository can see",
                        pr.head()
                    )));
                }
                let new_pr = if *create_pr && github.pr_for_branch(pr.head())?.is_none() {
                    Some(super::post::CreatePr {
                        title: pr.default_pr_title()?,
                        body: String::new(),
                    })
                } else {
                    None
                };
                let synced = super::post::sync(&pr, github, new_pr.as_ref())?;
                writeln!(out, "{}", synced.summary())
                    .map_err(|e| Error::LocalPr(format!("Couldn't print what was synced: {e}")))
            }
            ReviewCommand::Move {
                comment,
                local,
                head,
                base,
                ..
            } => pr_by(repo, Arc::clone(&github), head, base, &None, &None)?
                .move_comment(comment, *local),
            ReviewCommand::Fetch { head, base } => {
                let pr = pr_by(repo, Arc::clone(&github), head, base, &None, &None)?;
                pr.fetch(&github_backend(&pr, github)?)
            }
            ReviewCommand::Walkthrough { command } => match command {
                crate::cli::WalkthroughCommand::Set {
                    from,
                    file,
                    replace,
                    agent,
                    head,
                    base,
                } => {
                    let raw = match file {
                        Some(path) => std::fs::read_to_string(path).map_err(|e| {
                            Error::LocalPr(format!("Couldn't read walkthrough file {path}: {e}"))
                        })?,
                        None => {
                            let mut buf = String::new();
                            input.read_to_string(&mut buf).map_err(|e| {
                                Error::LocalPr(format!("Couldn't read walkthrough manifest: {e}"))
                            })?;
                            buf
                        }
                    };
                    let manifest: super::walkthrough::Manifest = serde_json::from_str(&raw)
                        .map_err(|e| {
                            Error::LocalPr(format!("Invalid walkthrough manifest JSON: {e}"))
                        })?;
                    let pr = pr_by(repo, Arc::clone(&github), head, base, &None, &None)?;
                    let (chapter_num, chapter) =
                        pr.set_walkthrough(from.as_deref(), manifest, agent.clone(), *replace)?;
                    let from_short = &chapter.from_oid[..chapter.from_oid.len().min(7)];
                    let to_short = &chapter.to_oid[..chapter.to_oid.len().min(7)];
                    writeln!(
                        out,
                        "Walkthrough chapter {chapter_num} saved ({} steps, {from_short}..{to_short})",
                        chapter.steps.len()
                    )
                    .map_err(|e| Error::LocalPr(format!("Couldn't print the result: {e}")))
                }
                crate::cli::WalkthroughCommand::Show { head, base } => {
                    let pr = pr_by(repo, Arc::clone(&github), head, base, &None, &None)?;
                    let md = super::walkthrough::format_markdown(&pr.walkthroughs()?);
                    out.write_all(md.as_bytes())
                        .map_err(|e| Error::LocalPr(format!("Couldn't print walkthroughs: {e}")))
                }
                crate::cli::WalkthroughCommand::Clear { id, head, base } => {
                    let pr = pr_by(repo, Arc::clone(&github), head, base, &None, &None)?;
                    let removed = pr.clear_walkthroughs(id.as_deref())?;
                    writeln!(out, "Cleared {removed} walkthrough chapter(s)")
                        .map_err(|e| Error::LocalPr(format!("Couldn't print the result: {e}")))
                }
            },
            ReviewCommand::Progress {
                message,
                done,
                agent,
                head,
                base,
            } => {
                let pr = pr_by(repo, Arc::clone(&github), head, base, &None, &None)?;
                if *done {
                    pr.messages().finish_whole()
                } else {
                    let body = match message {
                        Some(msg) => msg.clone(),
                        None => {
                            let mut buf = String::new();
                            input.read_to_string(&mut buf).map_err(|e| {
                                Error::LocalPr(format!("Couldn't read progress message: {e}"))
                            })?;
                            buf
                        }
                    };
                    pr.messages().whole_progress(&body, agent.as_deref())
                }
            }
        }
    }

    /// The GitHub PR of `local`'s branch.
    fn github_backend(local: &LocalBackend, github: Arc<dyn GitHub>) -> Res<GitHubBackend> {
        let pr = github
            .pr_for_branch(local.head())?
            .ok_or_else(|| Error::Gh(format!("{} has no open GitHub PR", local.head())))?;
        Ok(GitHubBackend { github, pr })
    }

    /// The local PR `head` into `base`, whose comments are labelled with `agent`'s name, and carry
    /// its `session`, if given.
    /// It isn't compared with GitHub, as opening the PR and sync compare it: what an agent writes
    /// is about the branch as it is here.
    fn pr_by(
        repo: Repository,
        github: Arc<dyn GitHub>,
        head: &Option<String>,
        base: &Option<String>,
        agent: &Option<String>,
        session: &Option<String>,
    ) -> Res<LocalBackend> {
        let pr = local_pr(repo, github, head, base)?;
        Ok(match agent {
            Some(agent) => pr.with_agent(agent.clone(), session.clone()),
            None => pr,
        })
    }

    /// `pr`, writing local-only comments if `local`, and draft comments if `draft`; by default,
    /// as [`LocalBackend::with_bucket`] says.
    fn with_bucket(pr: LocalBackend, local: bool, draft: bool) -> LocalBackend {
        match (local, draft) {
            (true, _) => pr.with_bucket(true),
            (_, true) => pr.with_bucket(false),
            _ => pr,
        }
    }

    /// The local PR `head` into `base`, saying on stderr if it wasn't checked against GitHub.
    fn local_pr(
        repo: Repository,
        github: Arc<dyn GitHub>,
        head: &Option<String>,
        base: &Option<String>,
    ) -> Res<LocalBackend> {
        let pr = LocalBackend::new(Rc::new(repo), github, head.clone(), base.clone())?;
        // On stderr, which is not what a command prints, such as JSON.
        if let Some(unchecked) = pr.unchecked() {
            eprintln!("{unchecked}");
        }
        Ok(pr)
    }

    /// The consent `--publish` gives.
    fn consent(publish: bool) -> super::remote::Consent {
        if publish {
            super::remote::Consent::Publish
        } else {
            super::remote::Consent::Private
        }
    }

    /// A comment or reply, `what`, read from `input`, without the newline it ends with.
    fn read_body(input: &mut impl Read, what: &str) -> Res<String> {
        let mut body = String::new();
        input
            .read_to_string(&mut body)
            .map_err(|e| Error::LocalPr(format!("Couldn't read the {what}: {e}")))?;
        if body.trim().is_empty() {
            return Err(Error::LocalPr(format!(
                "Nothing to {what}: the {what} on stdin is empty"
            )));
        }
        Ok(body.trim_end().to_owned())
    }
}
