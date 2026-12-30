//! Review a GitHub PR: check it out, see its diff with GitHub's Viewed
//! checkbox on each file, tick them off, open a line on GitHub, and write
//! comments in a box in the diff.

use super::Action;
use crate::{
    Res,
    app::{App, KeyUse, PromptParams},
    error::Error,
    git::diff::Diff,
    item_data::ItemData,
    pipeline_app::Choice,
    pr::{
        self, CommentEditor, Deletion, EditorTarget, OpenThreads, Side, ThreadsOf, ViewedState,
        Written,
        github::{GitHubPr, PrState as GitHubPrState},
        local::{self, LocalBackend, Purpose},
        remote::Consent,
        workspace::WorkspaceThreads,
    },
    prompt::HistoryKind,
    screen,
    term::Term,
    text_area::{Outcome, TextArea},
    threads::{
        acp::Session,
        messages::{Recipient, Route},
    },
};
use crossterm::event::KeyEvent;
use std::{
    rc::Rc,
    sync::{Arc, mpsc},
};

const NO_REVIEW: &str = "No review here: R R opens one";
const NOT_ON_GITHUB: &str = "This PR's comments are not on GitHub";
const PR_NOT_ON_GITHUB: &str = "This PR is not on GitHub";
const NOT_THE_PRS: &str =
    "Couldn't send: the diff is not the PR's, as its command was changed with :";

/// Open a review: DWIM on commit row(s) (`C~1..C` for one commit, `oldest~1..newest` for a visual
/// selection of commits), or else the current branch's review (`<base>..HEAD`).
pub(crate) fn pr_current() -> Option<Action> {
    Some(Rc::new(|app, term| {
        let selected = app.screen().selected_items();
        let commit_oids: Vec<&str> = selected
            .iter()
            .filter_map(|item| match &item.data {
                ItemData::Commit { oid, .. } => Some(oid.as_str()),
                _ => None,
            })
            .collect();
        if !commit_oids.is_empty() && commit_oids.len() == selected.len() {
            let repo = app.state.repo()?;
            let head = crate::git::oid(commit_oids[0])
                .map_err(|e| Error::LocalPr(format!("Invalid commit hash: {e}")))?;
            let oldest_oid = crate::git::oid(commit_oids[commit_oids.len() - 1])
                .map_err(|e| Error::LocalPr(format!("Invalid commit hash: {e}")))?;
            let merge_base = repo
                .find_commit(oldest_oid)
                .map_err(|e| Error::LocalPr(format!("Couldn't find commit: {e}")))?
                .parent_id(0)
                .map_err(|_| {
                    Error::LocalPr("Couldn't review root commit: it has no parent".to_owned())
                })?;
            let local = match LocalBackend::stored(Rc::clone(&repo), Arc::clone(&app.state.github))?
            {
                Some(local) => local,
                None => LocalBackend::for_current_branch(repo, Arc::clone(&app.state.github))?,
            };
            show_pr_at(app, term, local, Some(local::Version { head, merge_base }))?;
            return Ok(());
        }
        open_current(app, term, None)
    }))
}

/// Open the PR's page on GitHub: the PR on screen, or else the current branch's.
pub(crate) fn pr_open_on_github() -> Option<Action> {
    Some(Rc::new(|app, _term| {
        let on_screen = app.screen().threads().cloned();
        let url = if let Some(local) = on_screen.as_ref().and_then(|t| t.local()) {
            match local.url() {
                Some(url) => Some(url),
                None => {
                    app.take_github_answer(true)?;
                    local.url()
                }
            }
        } else {
            let repo = app.state.repo()?;
            if let Some(url) =
                LocalBackend::stored(Rc::clone(&repo), Arc::clone(&app.state.github))?
                    .and_then(|local| local.url())
            {
                Some(url)
            } else {
                let branch = local::current_branch(&repo)?;
                app.state.github.pr_for_branch(&branch)?.map(|pr| pr.url)
            }
        };
        match url {
            Some(url) => app.state.github.open(&url),
            None => {
                app.display_error(PR_NOT_ON_GITHUB);
                Ok(())
            }
        }
    }))
}

/// Toggle between the PR's guided walkthrough view and its standard full diff.
pub(crate) fn pr_toggle_walkthrough() -> Option<Action> {
    Some(Rc::new(|app, _term| {
        let Some(threads) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        let Some(pr) = threads.pr() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        if pr.view.get() == pr::PrView::Walkthrough {
            pr.view.set(pr::PrView::Full);
        } else {
            threads.reread_threads()?;
            if pr.walkthroughs.borrow().is_empty() {
                app.display_error("No walkthrough for this review; use @/ to ask an agent");
                return Ok(());
            }
            pr.view.set(pr::PrView::Walkthrough);
        }
        app.screen_mut().refresh()?;
        Ok(())
    }))
}

/// Open the current branch's review, which must be linked to the GitHub PR `expected` if given.
pub(crate) fn open_current(app: &mut App, term: &mut Term, expected: Option<u64>) -> Res<()> {
    let repo = app.state.repo()?;
    if expected.is_none()
        && let Some(local) = LocalBackend::stored(Rc::clone(&repo), Arc::clone(&app.state.github))?
    {
        // How the branch stands against the PR as GitHub last described it is said now, and
        // again once GitHub answers if that has changed.
        let checked = match local.linked_pr() {
            Some(pr) => local
                .compare_with_github(Some(&pr), Purpose::Review)
                .map_err(local::opening)?,
            None => Default::default(),
        };
        if let Some(warning) = &checked.warning {
            app.confirm_default_yes(term, format!("{warning} Open your local branch anyway?"))?;
        }
        let is_linked = local.linked_pr().is_some();
        confirm_authors(app, term, &local)?;
        let pr = show_pr(app, term, local)?;
        if let Some(note) = &checked.note {
            app.display_info(note.clone());
        }
        if is_linked {
            return app.ask_github(ask_github(app, pr, Some(checked), None));
        }
        return Ok(());
    }
    let local = LocalBackend::for_current_branch(repo, Arc::clone(&app.state.github))?;
    // A PR not checked against GitHub, as gh couldn't say what it is, says so instead.
    let checked = if local.unchecked().is_some() || local.is_github_offline() {
        Default::default()
    } else {
        local
            .compare_with_github(local.linked_pr().as_ref(), Purpose::Review)
            .map_err(local::opening)?
    };
    if let Some(warning) = checked.warning {
        app.confirm_default_yes(term, format!("{warning} Open your local branch anyway?"))?;
    }
    let note = checked.note;
    if let Some(expected) = expected
        && local.linked_number() != Some(expected)
    {
        return Err(Error::Gh(format!(
            "Couldn't open PR #{expected}: the branch checked out for it has {}",
            match local.linked_number() {
                Some(number) => format!("GitHub's PR #{number}"),
                None => "no GitHub PR".to_owned(),
            }
        )));
    }
    confirm_authors(app, term, &local)?;
    // GitHub was asked for the PR just now: only its reviews are to be fetched.
    local.fetch_linked()?;
    let unchecked = local.unchecked().map(str::to_owned);
    show_pr(app, term, local)?;
    rebuild_status(app)?;
    if let Some(unchecked) = unchecked {
        app.display_error(unchecked);
    }
    if let Some(note) = note {
        app.display_info(note);
    }
    Ok(())
}

/// Ask the user to go on if the PR's commits are by more than one author, as they would be if
/// its base were wrong.
fn confirm_authors(app: &mut App, term: &mut Term, local: &LocalBackend) -> Res<()> {
    let authors = local.commit_authors()?;
    if authors.len() > 1 {
        app.confirm_default_yes(
            term,
            format!(
                "Commits by {} authors: {}. Open?",
                authors.len(),
                authors.join(", ")
            ),
        )?;
    }
    Ok(())
}

/// Sync the current branch's PR with GitHub (see [`pr::post::sync`]): if the branch is out of
/// step with GitHub and a safe git command can reconcile it (fetch, non-forced push, or
/// fast-forward), ask to run it first; then add every draft comment to the user's pending review
/// on GitHub and fetch. With no PR on GitHub, ask before creating one.
pub(crate) fn pr_sync() -> Option<Action> {
    Some(Rc::new(|app, term| {
        app.take_github_answer(true)?;
        // The PR on screen, if it is a local PR's, which may be into another base than the
        // default.
        let on_screen = app.screen().threads().cloned();
        let for_current_branch;
        let local = match on_screen.as_ref().and_then(|pr| pr.local()) {
            Some(local) => local,
            None => {
                for_current_branch = LocalBackend::for_current_branch(
                    app.state.repo()?,
                    Arc::clone(&app.state.github),
                )?;
                &for_current_branch
            }
        };
        let pr = reconcile_for_sync(app, term, local)?;
        // Creating a PR makes the branch visible to everyone who can see the repository.
        let create_pr = if pr.is_none() {
            let default_title = local.default_pr_title()?;
            let title = app.prompt(
                term,
                &PromptParams {
                    prompt: "No PR on GitHub — draft PR title".into(),
                    create_default_value: Box::new(move |_| Some(default_title.clone())),
                    prefill: true,
                    ..Default::default()
                },
            )?;
            if title.trim().is_empty() {
                return Err(Error::Gh(
                    "Couldn't create a PR: title can't be empty".to_owned(),
                ));
            }
            let body = app.prompt(
                term,
                &PromptParams {
                    prompt: "Draft PR body".into(),
                    ..Default::default()
                },
            )?;
            Some(pr::post::CreatePr { title, body })
        } else {
            None
        };
        let github = Arc::clone(&app.state.github);
        let synced = pr::post::sync(local, github, create_pr.as_ref());
        // What sync did is shown, as drafts it moved, even when it posted nothing.
        reread_pr(app)?;
        app.update_screens()?;
        app.display_info(synced?.summary());
        Ok(())
    }))
}

/// Reconcile the local branch with GitHub before `O s` syncs reviews, asking `y/n` before running
/// any safe git command (fetch, non-forced push, or fast-forward). Refuses without prompting when
/// the branch has diverged or its base has unpushed commits.
fn reconcile_for_sync(
    app: &mut App,
    term: &mut Term,
    local: &LocalBackend,
) -> Res<Option<GitHubPr>> {
    let mut last_shortfall = None;
    let mut pushed: Option<String> = None;
    loop {
        let pr =
            local::wait_for_pr_head(app.state.github.as_ref(), local.head(), pushed.as_deref())?;
        pushed = None;
        match local.standing(pr.as_ref(), Purpose::Post)? {
            Ok(_) => return Ok(pr),
            Err(out_of_step) => {
                let failed_to_advance = last_shortfall.as_ref() == Some(&out_of_step.shortfall);
                let Some((shown, cmd, is_push)) = (!failed_to_advance)
                    .then(|| sync_fix_command(&out_of_step, pr.as_ref()))
                    .flatten()
                else {
                    let prefix = if pr.is_none() {
                        "Couldn't create a PR"
                    } else {
                        "Couldn't sync"
                    };
                    return Err(Error::Gh(format!("{prefix}: {out_of_step}")));
                };
                let prompt = format!("{}. Run `{shown}`?", out_of_step.problem());
                app.confirm(term, prompt)?;
                app.run_cmd(term, &[], cmd)?;
                last_shortfall = Some(out_of_step.shortfall);
                if is_push {
                    pushed = local.pushed()?;
                }
            }
        }
    }
}

/// The safe git command that resolves `out_of_step` for `O s`, together with how to display it and
/// whether it pushes commits to GitHub. Returns `None` when the user must reconcile manually.
fn sync_fix_command(
    out_of_step: &crate::pr::standing::OutOfStep,
    pr: Option<&GitHubPr>,
) -> Option<(String, std::process::Command, bool)> {
    use crate::pr::standing::Shortfall;
    let (branch, remote) = (&out_of_step.branch, &out_of_step.remote);
    let mut cmd = std::process::Command::new("git");
    match &out_of_step.shortfall {
        Shortfall::NotHere { .. } | Shortfall::BaseBehind => {
            cmd.args(["fetch", remote]);
            Some((format!("git fetch {remote}"), cmd, false))
        }
        Shortfall::Ahead { .. } => {
            cmd.args(["push", remote, branch]);
            Some((format!("git push {remote} {branch}"), cmd, true))
        }
        Shortfall::NotOnGitHub => {
            cmd.args(["push", "-u", remote, branch]);
            Some((format!("git push -u {remote} {branch}"), cmd, true))
        }
        Shortfall::Behind { .. } => {
            if let Some(pr) = pr {
                let short = &pr.head_oid[..pr.head_oid.len().min(7)];
                cmd.args(["merge", "--ff-only", &pr.head_oid]);
                Some((format!("git merge --ff-only {short}"), cmd, false))
            } else {
                cmd.args(["pull", "--ff-only", remote, branch]);
                Some((format!("git pull --ff-only {remote} {branch}"), cmd, false))
            }
        }
        Shortfall::Diverged(_) | Shortfall::BaseNotOnGitHub { .. } => None,
    }
}

/// Show the threads of the PR on screen, or else of the current branch's, which is opened, in a
/// view of their own, each as on the PR's screen, narrowed as words are typed to those that match
/// them, and go to the one chosen in the PR's diff, or if it is not there, wherever it is (see
/// [`go_to_thread`]).
pub(crate) fn pr_threads() -> Option<Action> {
    Some(Rc::new(show_threads))
}

/// Whether `data` is a thread's first row, where the thread view's cursor stops.
fn is_thread(data: &ItemData) -> bool {
    matches!(data, ItemData::ReviewThread { .. })
}

/// The thread view (see [`pr_threads`]). While words are typed, up and down (or ctrl+p and ctrl+n)
/// move between threads, alt+up and alt+down step through what was typed before, as up and down do
/// in the other prompts, enter or right goes to the thread under the cursor, and esc clears what
/// was typed, or, with nothing typed, closes the view.
fn show_threads(app: &mut App, term: &mut Term) -> Res<()> {
    // With no threads on screen (or on the status screen, which carries workspace threads for its
    // unstaged diff), open the current branch's review, as `R R` does.
    if app.screen().threads().is_none() || app.screen().is_status {
        open_current(app, term, None)?;
    }
    let threads = app
        .screen()
        .threads()
        .cloned()
        .expect("threads just opened");
    let pattern = Rc::new(std::cell::RefCell::new(String::new()));
    let (view_threads, view_pattern, repo) = (
        Rc::clone(&threads),
        Rc::clone(&pattern),
        app.state.repo.clone(),
    );
    let config_dir = app.state.config_dir();
    let size = term.size().map_err(Error::Term)?;
    let screen = screen::Screen::new(
        app.render_params(size),
        Box::new(move |params| {
            let config = &params.config;
            let options = comment_options(&view_threads, config, &config_dir, &params.features);
            Ok(screen::threads::thread_view(
                &view_threads,
                repo.as_deref(),
                &options,
                &view_pattern.borrow(),
                &params,
                &config_dir,
            ))
        }),
    )?;
    app.state.screens.push(screen);
    app.screen_mut().select_revealing(is_thread);

    let narrow = |app: &mut App, pattern: &std::cell::RefCell<String>, value: &str| {
        *pattern.borrow_mut() = value.to_owned();
        let refreshed = app.screen_mut().refresh();
        app.screen_mut().select_revealing(is_thread);
        if let Err(e) = refreshed {
            app.display_error(e.to_string());
        }
    };
    let (edited, cleared) = (Rc::clone(&pattern), Rc::clone(&pattern));
    let answer = app.prompt(
        term,
        &PromptParams {
            prompt: "Threads".into(),
            history: Some(HistoryKind::ThreadFilter),
            on_edit: Some(Box::new(move |app, value| narrow(app, &edited, value))),
            on_key: Some(Box::new(move |app, key| {
                use crossterm::event::{KeyCode, KeyModifiers};
                match (key.code, key.modifiers) {
                    (KeyCode::Down, KeyModifiers::NONE)
                    | (KeyCode::Char('n'), KeyModifiers::CONTROL) => {
                        app.screen_mut().select_adjacent_matching(is_thread, false);
                        KeyUse::Taken
                    }
                    (KeyCode::Up, KeyModifiers::NONE)
                    | (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
                        app.screen_mut().select_adjacent_matching(is_thread, true);
                        KeyUse::Taken
                    }
                    (KeyCode::Right, _) => KeyUse::Answers,
                    (KeyCode::Esc, _) if !app.state.prompt.state.value.is_empty() => {
                        app.state.prompt.state.value.clear();
                        app.state.prompt.state.move_to(0);
                        narrow(app, &cleared, "");
                        KeyUse::Taken
                    }
                    _ => KeyUse::Typed,
                }
            })),
            ..Default::default()
        },
    );
    let chosen = match app.screen().selected_target() {
        ItemData::ReviewThread { thread_id, .. } | ItemData::ReviewComment { thread_id, .. } => {
            Some(thread_id)
        }
        _ => None,
    };
    app.state.screens.pop();
    match answer {
        Ok(_) => {}
        Err(Error::PromptAborted) => return Ok(()),
        Err(e) => return Err(e),
    }
    let Some(chosen) = chosen else {
        app.display_error("No thread matches");
        return Ok(());
    };
    go_to_thread(app, term, &threads, &chosen)
}

/// Go to the thread `id` of `threads`, those of the screen in view: on that screen, or else, for a
/// workspace's, in the file it is on, or else, as when its file is gone or is no longer in the
/// review's diff, on a screen of its own.
fn go_to_thread(app: &mut App, term: &mut Term, threads: &Rc<OpenThreads>, id: &str) -> Res<()> {
    let select = |app: &mut App| {
        app.screen_mut().select_revealing(
            |data| matches!(data, ItemData::ReviewThread { thread_id, .. } if thread_id == id),
        )
    };
    if select(app) {
        return Ok(());
    }
    let thread = threads
        .threads
        .borrow()
        .iter()
        .find(|thread| thread.id == id)
        .cloned()
        .ok_or_else(|| Error::Threads("The thread was deleted".to_owned()))?;
    let on_file = matches!(
        thread.subject,
        crate::threads::Subject::Line | crate::threads::Subject::File
    ) && thread.commit.is_none();
    if threads.pr().is_none() && on_file && app.state.workspace_root()?.join(&thread.path).is_file()
    {
        let line = thread.line.map(|(_, line)| line);
        open_file_view(app, term, thread.path.clone(), line)?;
        if select(app) {
            return Ok(());
        }
        app.state.screens.pop();
    }
    // It says where the thread was, if its file has gone since the threads were read.
    threads.reread_threads()?;
    let params = app.render_params(term.size().map_err(Error::Term)?);
    let screen = screen::threads::thread_alone(params, threads, id)?;
    app.state.screens.push(screen);
    select(app);
    Ok(())
}

/// Open a screen with the diff of the review `local`, with its checkboxes and threads.
fn show_pr(app: &mut App, term: &mut Term, local: LocalBackend) -> Res<Rc<OpenThreads>> {
    show_pr_at(app, term, local, None)
}

/// Open a screen with the diff of the review `local`, at `version` if given, as [`show_pr`]
/// does.
fn show_pr_at(
    app: &mut App,
    term: &mut Term,
    local: LocalBackend,
    version: Option<local::Version>,
) -> Res<Rc<OpenThreads>> {
    let pr = Rc::new(OpenThreads::for_review(local, version)?);
    let pr_state = pr.pr().expect("a review's threads");
    let repo = app.state.repo()?;

    let size = term.size().map_err(Error::Term)?;
    let screen = screen::pager::review(
        repo,
        app.render_params(size),
        Rc::clone(&pr),
        vec!["git".into(), "diff".into(), pr_state.diff_range()?],
    )?;
    *pr_state.git.borrow_mut() = screen.git_command.clone();
    app.state.screens.push(screen);
    tell_finished_pr(app, &pr);
    Ok(pr)
}

/// Open the file under the cursor whole, as committed, at the cursor's line, to comment on its
/// lines for an agent to answer (see [`LocalBackend::for_files`]); or, where no file is under the
/// cursor, or in the file view, open the files pipeline app to choose one.
pub(crate) fn open_file(target: &ItemData) -> Option<Action> {
    let under_cursor = match target {
        ItemData::Untracked(path) => Some((path.to_string_lossy().into_owned(), None)),
        _ => target.diff_file().map(|(diff, file_i)| {
            let line = line_of(target).map(|(_, line)| line);
            (pr::file_path(diff, file_i), line)
        }),
    };
    Some(Rc::new(move |app, term| {
        match (&under_cursor, app.screen().file.is_some()) {
            (Some((path, line)), false) => open_file_view(app, term, path.clone(), *line),
            _ => crate::pipeline_app::open_app(app, term, "files"),
        }
    }))
}

/// Open workspace threads for `repo`'s working tree.
pub(crate) fn open_workspace_threads(repo: &git2::Repository) -> Res<Rc<OpenThreads>> {
    let ws = WorkspaceThreads::for_repo(repo)?;
    Ok(Rc::new(OpenThreads::for_workspace(ws)?))
}

/// Open workspace threads for `root` without a git repository.
pub(crate) fn open_workspace_threads_for_root(root: std::path::PathBuf) -> Res<Rc<OpenThreads>> {
    let ws = WorkspaceThreads::new(root, None)?;
    Ok(Rc::new(OpenThreads::for_workspace(ws)?))
}

/// Open workspace threads in commit-only mode (for `git log` / `git show`).
pub(crate) fn open_commit_threads(
    repo: &git2::Repository,
    show_unattached: bool,
) -> Res<Rc<OpenThreads>> {
    let ws = WorkspaceThreads::for_repo(repo)?;
    Ok(Rc::new(OpenThreads::for_commits(ws, show_unattached)?))
}

/// After `:` edits a pager screen's git command, attach workspace threads if the new command diffs
/// the working tree or shows commits, or detach them if it no longer does. Leaves PR screens
/// untouched.
pub(crate) fn sync_workspace_threads(
    screen: &mut screen::Screen,
    repo: &git2::Repository,
) -> Res<()> {
    if screen.threads().is_some_and(|t| t.pr().is_some()) {
        return Ok(());
    }
    let mode = if repo.workdir().is_some() {
        screen.git_command.as_ref().and_then(|git| {
            let git = git.borrow();
            if git.is_workdir_diff(repo) {
                Some((false, false))
            } else if git.is_commit_view() {
                Some((true, git.is_log()))
            } else {
                None
            }
        })
    } else {
        None
    };
    let current = screen
        .threads()
        .map(|t| (t.commits_only, t.show_unattached_commits));
    if mode != current {
        match mode {
            Some((false, _)) => screen.show_threads(open_workspace_threads(repo)?),
            Some((true, show_unattached)) => {
                screen.show_threads(open_commit_threads(repo, show_unattached)?);
            }
            None => screen.hide_threads(),
        }
    }
    Ok(())
}

/// Build the file view screen for `disk_path` (displayed as `display_path` relative to `root`), at
/// `line` if given, with workspace threads under their lines. Works with or without a git
/// repository.
pub(crate) fn file_screen(
    repo: Option<Rc<git2::Repository>>,
    root: std::path::PathBuf,
    params: crate::items::RenderParams,
    disk_path: std::path::PathBuf,
    display_path: String,
    line: Option<u32>,
) -> Res<crate::screen::Screen> {
    let ws = WorkspaceThreads::new(root, repo.as_deref())?;
    let threads = Rc::new(OpenThreads::for_workspace(ws)?);
    let mut screen = screen::pager::whole(repo, params, disk_path, display_path.clone(), threads)?;
    screen.file = Some(display_path);
    if let Some(line) = line {
        screen.select_matching(is_new_line(line));
    }
    Ok(screen)
}

/// `path` without the `\\?\` that canonicalizing a path gives it on Windows, where it is a
/// drive's path, as few programs a `visit-command` runs take it.
fn without_verbatim_prefix(path: &std::path::Path) -> std::path::PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => std::path::PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// Run `visit-command` for a visit to `disk_path` at `line`, in `dir`, without waiting for it.
fn run_visit_command(
    command: &str,
    disk_path: &std::path::Path,
    line: Option<u32>,
    dir: std::path::PathBuf,
) {
    let path = std::fs::canonicalize(disk_path).unwrap_or_else(|_| disk_path.to_path_buf());
    let path = without_verbatim_prefix(&path);
    let location = match line {
        Some(line) => format!("{}:{line}", path.display()),
        None => path.display().to_string(),
    };
    let location = shell_words::quote(&location).into_owned();
    let command = crate::template::fill_known(command, &[("location", location)]);
    std::thread::spawn(move || {
        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(&command)
            .current_dir(dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

/// Open the file view: the file at `path` whole, as in the working tree, at `line`, with
/// workspace threads under their lines.
pub(crate) fn open_file_view(
    app: &mut App,
    term: &mut Term,
    path: String,
    line: Option<u32>,
) -> Res<()> {
    let size = term.size().map_err(Error::Term)?;
    let root = app.state.workspace_root()?;
    let disk_path = root.join(&path);
    // The user chose this file from within delta tui: a visit, as `delta tui <file>`, which
    // scripts and agents run, is not.
    if let Some(command) = app.state.config.general.visit_command.clone() {
        // `{location}` is quoted for the shell where it is filled in, so inside the command's own
        // quotes a file's name could end them and run what follows.
        match crate::template::placeholders_outside_quotes(&command, |name| name == "location") {
            Ok(()) => run_visit_command(&command, &disk_path, line, root.clone()),
            Err(_) => {
                app.display_error("visit-command: {location} is inside quotes: put it outside them")
            }
        }
    }
    let screen = file_screen(
        app.state.repo.clone(),
        root,
        app.render_params(size),
        disk_path,
        path,
        line,
    )?;
    app.state.screens.push(screen);
    Ok(())
}

/// The new side's number of the line `data` is, if it is a line of a diff.
pub(crate) fn new_line_of(data: &ItemData) -> Option<u32> {
    match line_of(data)? {
        (Side::New, line) => Some(line),
        (Side::Old, _) => None,
    }
}

/// Whether an item is `line` of its file's new side, to find the item among a screen's. Each hunk
/// is read once, for the first of its items asked about, rather than for each item as
/// [`new_line_of`] does, which takes seconds over a file of tens of thousands of lines.
pub(crate) fn is_new_line(line: u32) -> impl Fn(&ItemData) -> bool {
    // The hunk last read, and where the line is in it.
    type Read = (Rc<Diff>, usize, usize, Option<usize>);
    let read = std::cell::RefCell::new(None::<Read>);
    move |data| {
        let ItemData::HunkLine {
            diff,
            file_i,
            hunk_i,
            line_i,
            line_indices,
            ..
        } = data
        else {
            return new_line_of(data) == Some(line);
        };
        let mut read = read.borrow_mut();
        let index = match &*read {
            Some((of, file, hunk, index))
                if Rc::ptr_eq(of, diff) && (file, hunk) == (file_i, hunk_i) =>
            {
                *index
            }
            _ => {
                let index = diff.hunk_index_of_new_line(*file_i, *hunk_i, line);
                *read = Some((Rc::clone(diff), *file_i, *hunk_i, index));
                index
            }
        };
        // A side-by-side row of a removed line and an added line has both.
        index.is_some_and(|index| *line_i == index || line_indices.contains(&index))
    }
}

/// Once a push is done, ask GitHub again for the PR on screen, if there is one, as GitHub may
/// have it at the commits pushed, waiting for GitHub to have them (see [`local::ask`]).
pub(crate) fn after_push(app: &mut App, _term: &mut Term) -> Res<()> {
    let Some(pr) = app.screen().threads().cloned() else {
        return Ok(());
    };
    let Some(local) = pr.local() else {
        return Ok(());
    };
    let pushed = local.pushed()?;
    pr.repin()?;
    app.update_screens()?;
    app.ask_github(ask_github(app, pr, None, pushed))
}

/// Read the checkboxes and threads of the screen again, as recorded here, as they may have
/// changed elsewhere, such as by an agent.
pub(crate) fn reread_pr(app: &mut App) -> Res<()> {
    if let Some(threads) = app.screen().threads().cloned() {
        if let Some(pr) = threads.pr() {
            *pr.viewed.borrow_mut() = pr.local.viewed()?;
        }
        threads.repin()?;
        *threads.options.borrow_mut() = None;
        threads.markdown_cache.borrow_mut().clear();
    }
    Ok(())
}

/// Read the PR or workspace threads on screen again, as [`reread_pr`] does, and ask GitHub for it
/// again if it is a PR, as `g r` does: what GitHub says is drawn when it arrives.
pub(crate) fn refresh_pr(app: &mut App) -> Res<()> {
    reread_pr(app)?;
    app.update_screens()?;
    match app.screen().threads().cloned() {
        Some(pr) if pr.pr().is_some() => app.ask_github(ask_github(app, pr, None, None)),
        _ => Ok(()),
    }
}

/// Build the status screen again, if one is open, as it shows the current branch's PR as recorded
/// here, which asking GitHub may have changed: linked it to a GitHub PR, or found it merged.
fn rebuild_status(app: &mut App) -> Res<()> {
    for screen in &mut app.state.screens {
        if screen.is_status {
            screen.refresh()?;
        }
    }
    Ok(())
}

/// GitHub being asked for a local PR on screen, on a thread of its own, so that the screen can
/// be used meanwhile.
pub(crate) struct AskingGitHub {
    pub pr: Rc<OpenThreads>,
    /// For a PR being opened, what was said of how its branch stands against the PR as GitHub
    /// last described it, so that GitHub's answer says what has changed.
    opening: Option<local::Checked>,
    answer: mpsc::Receiver<Res<local::Answer>>,
}

impl AskingGitHub {
    /// GitHub's answer, if it has arrived, or once it has, if `wait`.
    pub fn answer(&self, wait: bool) -> Option<Res<local::Answer>> {
        let stopped = || Error::Gh("Couldn't ask GitHub: the thread asking it stopped".to_owned());
        match wait {
            true => Some(self.answer.recv().unwrap_or_else(|_| Err(stopped()))),
            false => match self.answer.try_recv() {
                Ok(answer) => Some(answer),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(stopped())),
            },
        }
    }
}

/// Start asking GitHub for the PR `pr`, if it is a local PR, waiting for GitHub to have it at the
/// commit `pushed`, if given (see [`local::ask`]). Its answer is for [`App::take_github_answer`].
pub(crate) fn ask_github(
    app: &App,
    pr: Rc<OpenThreads>,
    opening: Option<local::Checked>,
    pushed: Option<String>,
) -> Option<AskingGitHub> {
    let local = pr.local()?;
    let (github, head) = (Arc::clone(&app.state.github), local.head().to_owned());
    let (send, answer) = mpsc::channel();
    std::thread::spawn(move || {
        // Nothing is waiting for the answer once GitHub has been asked again, or gitu has quit.
        let _ = send.send(local::ask(github.as_ref(), &head, pushed.as_deref()));
    });
    Some(AskingGitHub {
        pr,
        opening,
        answer,
    })
}

/// Take GitHub's `answer` for the PR `asked` was for: copy it into the local PR, and draw the
/// PR's screen again, rendering its diff again only if the commits it is of have changed. A PR
/// being opened says how its branch stands against GitHub, if that isn't what it said.
pub(crate) fn apply_answer(
    app: &mut App,
    asked: AskingGitHub,
    answer: Res<local::Answer>,
) -> Res<()> {
    let AskingGitHub { pr, opening, .. } = asked;
    let pr_state = pr.pr().ok_or_else(|| {
        Error::LocalPr("Couldn't take GitHub's answer: screen is not a PR".to_owned())
    })?;
    pr_state.asking.set(false);
    let local = &pr_state.local;
    let (applied, checked) = match answer {
        Err(e) if opening.is_some() => (
            false,
            Err(Error::Gh(format!(
                "Couldn't check this branch against GitHub ({e}): it may need updating before you sync"
            ))),
        ),
        Err(e) => (false, Err(e)),
        Ok(local::Answer { pr, branch }) => match local.apply(pr) {
            Err(e) => (false, Err(e)),
            Ok(()) => (
                true,
                match opening {
                    Some(said) => local
                        .compare_with_answer(branch)
                        .map_err(local::opening)
                        .map(|checked| Some((said, checked))),
                    None => Ok(None),
                },
            ),
        },
    };
    rebuild_status(app)?;
    if applied {
        let version = pr_state.version.get();
        *pr_state.viewed.borrow_mut() = local.viewed()?;
        pr.repin()?;
        match pr_state.version.get() == version {
            true => app.redecorate_pr(&pr),
            false => {
                for screen in &mut app.state.screens {
                    if screen.threads().is_some_and(|on| Rc::ptr_eq(on, &pr)) {
                        screen.refresh()?;
                    }
                }
                app.stage_redraw();
            }
        }
    } else {
        app.redecorate_pr(&pr);
    }
    if let Some((said, checked)) = checked? {
        if let Some(warning) = checked
            .warning
            .filter(|warning| said.warning.as_ref() != Some(warning))
        {
            app.display_error(warning);
        }
        if let Some(note) = checked.note.filter(|note| said.note.as_ref() != Some(note)) {
            app.display_info(note);
        }
    }
    // GitHub may have said only now that the PR is merged or closed.
    tell_finished_pr(app, &pr);
    Ok(())
}

/// The options to draw the review's comments with, as delta's config sets them with `features`
/// in force, and whether delta draws side by side. delta settles all its options to answer, so
/// it is asked once for each set of features in force, and again after the review is read
/// again, rather than each time the rows are built.
pub(crate) fn comment_options(
    pr: &OpenThreads,
    config: &crate::config::Config,
    dir: &std::path::Path,
    features: &[String],
) -> Rc<screen::threads::CommentOptions> {
    let overlay = crate::diff_renderer::feature_overlay(features);
    if let Some((asked_with, options)) = &*pr.options.borrow()
        && *asked_with == overlay
    {
        return Rc::clone(options);
    }
    let values = config.general.diff_renderer.options.get(
        dir,
        overlay.as_deref(),
        &screen::threads::OPTION_NAMES,
    );
    let options = Rc::new(screen::threads::CommentOptions::of(
        &values,
        config.general.diff_renderer.color_mode,
    ));
    *pr.options.borrow_mut() = Some((overlay, Rc::clone(&options)));
    options
}

/// Tick or untick the Viewed checkbox of the file under the cursor, and, as GitHub does, fold the
/// file when ticking it.
pub(crate) fn toggle_viewed(target: &ItemData) -> Option<Action> {
    let file = match target {
        ItemData::ReviewThread { thread_id, .. } | ItemData::ReviewComment { thread_id, .. } => {
            FileOf::Thread(thread_id.clone())
        }
        _ => {
            let (diff, file_i) = target.diff_file()?;
            FileOf::Path(pr::file_path(diff, file_i), file_i)
        }
    };
    Some(Rc::new(move |app, _term| {
        app.take_github_answer(true)?;
        let Some(threads) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        let Some(pr) = threads.pr() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        let (path, target_file_i) = match &file {
            FileOf::Path(path, file_i) => (path.clone(), Some(*file_i)),
            FileOf::Thread(thread_id) => match threads.thread_file(thread_id) {
                Some(path) => (path, app.screen().current_delta_file_i()),
                None => {
                    app.display_error("This comment is not on a file");
                    return Ok(());
                }
            },
        };
        if pr.view.get() == pr::PrView::Walkthrough
            && let Some(file_i) = target_file_i
            && let Some(span) = pr.walkthrough_spans.borrow().get(file_i).cloned()
        {
            let span_key = span.key();
            let sibling_keys: Vec<String> = pr
                .walkthrough_spans
                .borrow()
                .iter()
                .filter(|s| s.chapter_id == span.chapter_id && s.path == path)
                .map(pr::WalkthroughSpan::key)
                .collect();
            let file_viewed = pr.viewed.borrow().get(&path) == Some(&ViewedState::Viewed);
            let span_checked = file_viewed || pr.walkthrough_viewed.borrow().contains(&span_key);
            if !span_checked {
                pr.walkthrough_viewed.borrow_mut().insert(span_key);
                let all_checked = !sibling_keys.is_empty()
                    && sibling_keys
                        .iter()
                        .all(|k| pr.walkthrough_viewed.borrow().contains(k));
                pr.local
                    .set_walkthrough_viewed(&pr.walkthrough_viewed.borrow())?;
                if all_checked {
                    pr.local.set_viewed(&path, true)?;
                    pr.viewed
                        .borrow_mut()
                        .insert(path.clone(), ViewedState::Viewed);
                }
                app.screen_mut().fold_file()?;
            } else {
                if file_viewed {
                    {
                        let mut wv = pr.walkthrough_viewed.borrow_mut();
                        for k in &sibling_keys {
                            if *k != span_key {
                                wv.insert(k.clone());
                            }
                        }
                        wv.remove(&span_key);
                    }
                    pr.local.set_viewed(&path, false)?;
                    pr.viewed
                        .borrow_mut()
                        .insert(path.clone(), ViewedState::Unviewed);
                } else {
                    pr.walkthrough_viewed.borrow_mut().remove(&span_key);
                }
                pr.local
                    .set_walkthrough_viewed(&pr.walkthrough_viewed.borrow())?;
            }
            return Ok(());
        }
        let viewed = pr.viewed.borrow().get(&path) != Some(&ViewedState::Viewed);
        pr.local.set_viewed(&path, viewed)?;
        let state = if viewed {
            ViewedState::Viewed
        } else {
            ViewedState::Unviewed
        };
        pr.viewed.borrow_mut().insert(path.clone(), state);
        if viewed {
            app.screen_mut().fold_file()?;
        }
        Ok(())
    }))
}

/// The file `x` ticks: one on screen, or the one a thread under the cursor is on.
enum FileOf {
    Path(String, usize),
    Thread(String),
}

/// Move a local comment to local-only, which sync never posts, or back to the draft review.
pub(crate) fn toggle_local_only(target: &ItemData) -> Option<Action> {
    let (thread_id, comment_id) = comment_of(target)?;
    Some(Rc::new(move |app, _term| {
        let Some(threads) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        let Some(local) = threads.local() else {
            app.display_error("A comment on a file is local-only: there is no PR to post it to");
            return Ok(());
        };
        let Some(comment) = threads.comment(&thread_id, &comment_id) else {
            app.display_error("The comment has been deleted");
            return Ok(());
        };
        if !comment.draft && !comment.local_only {
            app.display_error("Only a local comment can be moved: this one is on GitHub");
            return Ok(());
        }
        let to_local = !comment.local_only;
        local.move_comment(&comment_id, to_local)?;
        threads.reread_threads()?;
        app.screen_mut().redecorate();
        app.display_info(if to_local {
            "Moved the comment to local-only: sync won't post it"
        } else {
            "Moved the comment to your draft review: sync will post it"
        });
        Ok(())
    }))
}

/// Built-in canned agent prompts offered by `@@` (and bindable via `feature-key`). Any
/// user-defined `agent-prompt` with the same name overrides the built-in.
const BUILTIN_PROMPTS: [(&str, &str); 2] = [
    (
        "walkthrough",
        "Write a guided walkthrough of {range} using `delta tui review walkthrough set`. While you work, post brief status updates with `delta tui review progress \"...\"`. Start with a gentle overview of why the change exists, order steps by narrative flow, keep each step's explanation short and lucid (1-2 plain sentences — explain the idea, don't list every symbol visible in the diff), orient the reader in the call graph, and cover every +/- line exactly once.",
    ),
    (
        "review",
        "Review {range} and leave review comments on the diff using `delta tui threads comment`. While you work, post brief status updates with `delta tui review progress \"...\"`, and clear the status with `delta tui review progress --done` when finished.",
    ),
];

/// All available agent prompts (built-ins overridden by user-configured `agent-prompt` entries).
fn all_agent_prompts(config: &crate::config::Config) -> std::collections::BTreeMap<String, String> {
    let mut prompts: std::collections::BTreeMap<String, String> = BUILTIN_PROMPTS
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    for (k, v) in &config.general.agent_prompts {
        prompts.insert(k.clone(), v.clone());
    }
    prompts
}

/// Whether `name` is a built-in or user-configured agent prompt.
pub(crate) fn is_agent_prompt(config: &crate::config::Config, name: &str) -> bool {
    config.general.agent_prompts.contains_key(name)
        || BUILTIN_PROMPTS.iter().any(|(k, _)| *k == name)
}

/// Resolve an agent prompt value: if it starts with `@`, read the prompt text from that file path
/// (expanding leading `~/` and resolving relative paths against `workdir`).
fn resolve_prompt_template(template: &str, workdir: &std::path::Path) -> Res<String> {
    let trimmed = template.trim();
    let Some(raw_path) = trimmed.strip_prefix('@') else {
        return Ok(template.to_owned());
    };
    let raw_path = raw_path.trim();
    let path = if let Some(rest) = raw_path.strip_prefix("~/") {
        let home = std::env::var_os("HOME").ok_or_else(|| {
            Error::LocalPr(format!(
                "Couldn't read agent prompt file {raw_path}: HOME is not set"
            ))
        })?;
        std::path::PathBuf::from(home).join(rest)
    } else if raw_path == "~" {
        let home = std::env::var_os("HOME").ok_or_else(|| {
            Error::LocalPr("Couldn't read agent prompt file ~: HOME is not set".into())
        })?;
        std::path::PathBuf::from(home)
    } else {
        let p = std::path::PathBuf::from(raw_path);
        if p.is_relative() { workdir.join(p) } else { p }
    };
    std::fs::read_to_string(&path).map_err(|e| {
        Error::LocalPr(format!(
            "Couldn't read agent prompt file {}: {e}",
            path.display()
        ))
    })
}

/// A running `send-message-command`, or agent delta tui started, tracked by [`App`], with the
/// threads its message was sent from.
pub(crate) struct RunningMessage {
    pub(crate) threads: Rc<OpenThreads>,
    pub(crate) message: crate::threads::messages::StartedMessage,
}

/// Record what those running have written, in their threads, and show
/// what went wrong. When `wait` is true (synchronous tests), blocks until every running command
/// exits, and returns the first error.
pub(crate) fn poll_running_messages(app: &mut App, wait: bool) -> Res<()> {
    use std::sync::mpsc::TryRecvError;

    let running = std::mem::take(&mut app.state.running_messages);
    let mut still_running = Vec::new();
    let mut changed_threads: Vec<Rc<OpenThreads>> = Vec::new();
    let mut errors = vec![];
    let mut cancelled_any = false;

    for mut item in running {
        let mut exited = false;
        let mut changed = false;
        while !exited {
            let next = if wait {
                item.message.spawned.events.recv().ok()
            } else {
                match item.message.spawned.events.try_recv() {
                    Ok(event) => Some(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => None,
                }
            };
            let Some(event) = next else {
                exited = true;
                break;
            };
            let recorded = item.threads.of.messages().record(&mut item.message, event);
            changed = true;
            exited = recorded.exited;
            cancelled_any |= recorded.cancelled;
            errors.extend(recorded.errors);
        }
        if changed && !changed_threads.iter().any(|t| Rc::ptr_eq(t, &item.threads)) {
            changed_threads.push(Rc::clone(&item.threads));
        }
        if !exited {
            still_running.push(item);
        }
    }

    app.state.running_messages = still_running;
    for threads in changed_threads {
        if let Err(e) = threads.reread_threads() {
            errors.push(e);
        }
        app.redecorate_pr(&threads);
    }
    if cancelled_any {
        app.display_info("Agent cancelled");
    }
    let mut errors = errors.into_iter();
    let first = if wait { errors.next() } else { None };
    for error in errors {
        app.display_error(error.to_string());
    }
    match first {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// What is done once it is known how to send a message.
type Routed = Rc<dyn Fn(&mut App, &mut Term, Route) -> Res<()>>;

/// Find how to send `body`, about `thread` if given: with `send-message-command`, if it is set, or
/// else to agents, asking what session to start an agent from if the thread has none. Then do
/// `routed`, which may be after this returns, once the person has chosen a session.
fn route_message(
    app: &mut App,
    term: &mut Term,
    threads: &OpenThreads,
    body: &str,
    thread: Option<&str>,
    routed: Routed,
) -> Res<()> {
    if let Some(command) = app.state.config.general.send_message_command.clone() {
        return routed(app, term, Route::Command(command));
    }
    let agents = &app.state.config.general.agents;
    let mut recipients = threads.of.messages().recipients(body, thread, agents)?;
    for recipient in &mut recipients {
        let Recipient::Started { name, session, .. } = recipient else {
            continue;
        };
        // Another delta tui's agents are not known here.
        while let Some(message) = app
            .state
            .running_messages
            .iter()
            .map(|running| &running.message)
            .find(|message| {
                let same_thread = thread.is_some()
                    && message.thread_id.as_deref() == thread
                    && message.agent.as_ref() == Some(name);
                let recorded = session.as_ref().and_then(Session::recorded);
                let same_session = recorded.is_some() && message.session == recorded;
                same_thread || same_session
            })
        {
            if !message.replied {
                return Err(Error::Threads(format!(
                    "Couldn't send the message: {name} is still working on the last one. Wait for \
                     its answer, or stop it with ctrl+c"
                )));
            }
            // It is exiting, which it is given a few seconds to do.
            std::thread::sleep(std::time::Duration::from_millis(20));
            poll_running_messages(app, false)?;
        }
    }
    ask_sessions(app, term, recipients, routed)
}

/// Ask what session to start each agent of `recipients` from that has none, which says which agent
/// to start where it may be any of several, then do `routed`.
fn ask_sessions(
    app: &mut App,
    term: &mut Term,
    recipients: Vec<Recipient>,
    routed: Routed,
) -> Res<()> {
    let asked = recipients
        .iter()
        .enumerate()
        .find_map(|(i, recipient)| match recipient {
            Recipient::Started {
                name,
                command,
                session: None,
            } => Some((i, [(name.clone(), command.clone())].into())),
            Recipient::OneOf(agents) => Some((i, agents.clone())),
            _ => None,
        });
    let Some((i, agents)): Option<(usize, std::collections::BTreeMap<String, String>)> = asked
    else {
        let live = app.state.config.general.live_session_command.as_deref();
        let recipients = recipients
            .into_iter()
            .map(|recipient| with_live_command(recipient, live))
            .collect::<Res<_>>()?;
        return routed(app, term, Route::Agents(recipients));
    };
    let names: Vec<&str> = agents.keys().map(String::as_str).collect();
    if let Some(session_app) = app.state.config.general.session_command.clone() {
        let names = names.join(" ");
        let chosen = Rc::new(move |app: &mut App, term: &mut Term, answer: String| {
            let mut recipients = recipients.clone();
            recipients[i] = session_chosen(&answer, &agents)?;
            ask_sessions(app, term, recipients, Rc::clone(&routed))
        });
        return crate::pipeline_app::choose_session(app, term, &session_app, &names, chosen);
    }
    let [name] = names[..] else {
        return Err(crate::threads::messages::which_agent(names));
    };
    let answer = app.prompt(
        term,
        &PromptParams {
            prompt: format!("Start {name} from session").into(),
            create_default_value: Box::new(|_| Some(NEW_SESSION.to_owned())),
            ..Default::default()
        },
    )?;
    let mut recipients = recipients;
    recipients[i] = session_chosen(&answer, &agents)?;
    ask_sessions(app, term, recipients, routed)
}

/// `recipient`, to be sent the message with `live-session-command`, `command`, if its session is
/// open elsewhere.
fn with_live_command(recipient: Recipient, command: Option<&str>) -> Res<Recipient> {
    let Recipient::Started {
        name,
        session: Some(Session::Live(id)),
        ..
    } = recipient
    else {
        return Ok(recipient);
    };
    let error = |why: &str| Error::Threads(format!("Couldn't send the message: {why}"));
    let command = command.ok_or_else(|| {
        error("its session is open elsewhere: set live-session-command to send to it")
    })?;
    let fields = [("agent", &name), ("session", &id)]
        .map(|(field, value)| (field.to_owned(), value.clone()))
        .into();
    crate::template::placeholders_outside_quotes(command, |_| true).map_err(|field| {
        error(&format!(
            "live-session-command has {{{field}}} inside quotes: put it outside them"
        ))
    })?;
    let command = crate::pipeline_app::fill(command, &fields).map_err(|field| {
        error(&format!(
            "live-session-command has {{{field}}}, which is not {{agent}} or {{session}}"
        ))
    })?;
    Ok(Recipient::Started {
        name,
        command,
        session: Some(Session::Live(id)),
    })
}

/// The agent to start, of `agents`, as `answer` says: a session's id or `new`, then the agent's
/// name, which is needed only if there are several, then `live` to send to the session itself.
fn session_chosen(
    answer: &str,
    agents: &std::collections::BTreeMap<String, String>,
) -> Res<Recipient> {
    let error = |why: String| Err(Error::Threads(format!("Couldn't start an agent: {why}")));
    let mut words = answer.split_whitespace();
    let (session, name, live) = match (words.next(), words.next(), words.next(), words.next()) {
        (Some(session), name, None, None) => (session, name, false),
        (Some(session), name, Some("live"), None) if session != NEW_SESSION => {
            (session, name, true)
        }
        _ => return error(format!("'{answer}' is not a session")),
    };
    let name = match name {
        Some(name) => name,
        None if agents.len() == 1 => agents.keys().next().expect("there is one"),
        None => {
            return error(
                "session-app's choose key has to give the session's agent after its id".to_owned(),
            );
        }
    };
    let Some(command) = agents.get(name) else {
        return error(format!(
            "session {session} is {name}'s, which isn't one of {}",
            agents.keys().cloned().collect::<Vec<_>>().join(", ")
        ));
    };
    Ok(Recipient::Started {
        name: name.to_owned(),
        command: command.clone(),
        session: Some(match session {
            NEW_SESSION => Session::New,
            id if live => Session::Live(id.to_owned()),
            id => Session::CopyOf(id.to_owned()),
        }),
    })
}

/// What an agent is started from if no session is given.
const NEW_SESSION: &str = "new";

/// Send `body` to an agent for `threads` (whether workspace files or a local PR), by `route`.
fn send_message(
    app: &mut App,
    threads: &Rc<OpenThreads>,
    body: &str,
    thread: Option<&str>,
    route: Route,
    label: Option<&str>,
) -> Res<()> {
    let version = match threads.pr() {
        Some(pr) => Some(
            pr.version
                .get()
                .ok_or_else(|| Error::LocalPr(NOT_THE_PRS.to_owned()))?,
        ),
        None => None,
    };
    let started = threads
        .of
        .messages()
        .send(body, thread, version, route, label, || {
            threads.of.threads_markdown(version, thread)
        })?;
    if let Ok(working) = threads.of.messages().working() {
        *threads.working.borrow_mut() = working;
    }
    let running: Vec<RunningMessage> = started
        .into_iter()
        .map(|message| RunningMessage {
            threads: Rc::clone(threads),
            message,
        })
        .collect();
    app.start_running_messages(running)?;
    Ok(())
}

/// Expand `{range}`, `{from}`, `{to}`, `{head}`, `{base}`, `{file}`, and `{input}` in `template`.
fn expand_prompt_placeholders(
    app: &mut App,
    term: &mut Term,
    name: &str,
    template: &str,
    threads: &OpenThreads,
    file_under_cursor: Option<&str>,
) -> Res<Option<String>> {
    let mut out = if let Some(pr) = threads.pr()
        && let Some(version) = pr.version.get()
    {
        let local = &pr.local;
        let range = version.range();
        let from_oid = version.merge_base;
        template
            .replace("{range}", &range)
            .replace("{from}", &from_oid.to_string())
            .replace("{to}", &version.head.to_string())
            .replace("{head}", local.head())
            .replace("{base}", local.base())
    } else {
        template.to_owned()
    };
    if out.contains("{file}") {
        let Some(path) = file_under_cursor else {
            app.display_error(format!(
                "Prompt {name} needs a file under the cursor for {{file}}"
            ));
            return Ok(None);
        };
        out = out.replace("{file}", path);
    }
    if out.contains("{input}") {
        let input = match app.prompt(
            term,
            &PromptParams {
                prompt: name.to_owned().into(),
                ..Default::default()
            },
        ) {
            Ok(v) => v,
            Err(Error::PromptAborted) => return Ok(None),
            Err(e) => return Err(e),
        };
        out = out.replace("{input}", &input);
    }
    Ok(Some(out))
}

/// Send the named canned prompt `name` to an agent for the threads on screen (about the thread
/// under the cursor, or else the whole PR / workspace).
pub(crate) fn send_named_prompt(app: &mut App, term: &mut Term, name: &str) -> Res<()> {
    let Some(threads) = app.screen().threads().cloned() else {
        app.display_error(NO_REVIEW);
        return Ok(());
    };
    if let Some(pr_state) = threads.pr()
        && pr_state.version.get().is_none()
    {
        app.display_error(NOT_THE_PRS);
        return Ok(());
    }
    let prompts = all_agent_prompts(&app.state.config);
    let Some(raw) = prompts.get(name) else {
        app.display_error(format!("No agent prompt named {name}"));
        return Ok(());
    };
    let workdir = app.state.config_dir();
    let template = match resolve_prompt_template(raw, &workdir) {
        Ok(t) => t,
        Err(e) => {
            app.display_error(e.to_string());
            return Ok(());
        }
    };
    let selected = app.screen().get_selected_item().data.clone();
    let thread = comment_of(&selected).map(|(thread_id, _)| thread_id);
    let file_path = selected
        .diff_file()
        .map(|(diff, file_i)| pr::file_path(diff, file_i));
    let Some(body) =
        expand_prompt_placeholders(app, term, name, &template, &threads, file_path.as_deref())?
    else {
        return Ok(());
    };
    let label = name.to_owned();
    let (to_send, about) = (body.clone(), thread.clone());
    let sender = Rc::clone(&threads);
    let routed: Routed = Rc::new(move |app, _term, route| {
        send_message(
            app,
            &sender,
            &to_send,
            about.as_deref(),
            route,
            Some(&label),
        )?;
        app.screen_mut().redecorate();
        app.display_info("Message sent");
        Ok(())
    });
    route_message(app, term, &threads, &body, thread.as_deref(), routed)
}

/// Open the fuzzy picker listing built-in and user-configured agent prompts by name only, and
/// send the chosen prompt.
fn pick_and_send_prompt(app: &mut App, term: &mut Term) -> Res<()> {
    let prompts = all_agent_prompts(&app.state.config);
    let items: Vec<Choice> = prompts
        .keys()
        .map(|name| Choice::new(name.clone(), name.clone()))
        .collect();
    crate::pipeline_app::choose(
        app,
        term,
        "Agent prompt",
        items,
        false,
        Rc::new(|app, term, name| send_named_prompt(app, term, &name)),
    )
}

/// The names of the agents a message can mention: those connected, and those delta tui can start.
fn agent_names(app: &App, threads: &OpenThreads) -> Vec<String> {
    let mut names: Vec<String> = threads
        .of
        .messages()
        .connected()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|agent| agent.name)
        .chain(app.state.config.general.agents.keys().cloned())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// If the cursor in `value` (at char index `cursor`) is at the end of an `@<prefix>` token
/// (where `@` is at the start of `value` or preceded by whitespace), return `(at_byte, cursor_byte,
/// prefix)`.
fn mention_prefix_at_cursor(value: &str, cursor: usize) -> Option<(usize, usize, &str)> {
    let cursor_byte = value
        .char_indices()
        .nth(cursor)
        .map_or(value.len(), |(b, _)| b);
    let before = &value[..cursor_byte];
    let at_byte = before.rfind('@')?;
    if at_byte > 0 && !before.as_bytes()[at_byte - 1].is_ascii_whitespace() {
        return None;
    }
    let prefix = &before[at_byte + 1..];
    if !prefix
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    Some((at_byte, cursor_byte, prefix))
}

/// Update `app.state.prompt.data.completions` for any `@<prefix>` at the cursor.
fn update_mention_completions(app: &mut App, agents: &[String]) {
    let matches = mention_prefix_at_cursor(
        &app.state.prompt.state.value,
        app.state.prompt.state.position(),
    )
    .map(|(_, _, prefix)| {
        let lower = prefix.to_ascii_lowercase();
        agents
            .iter()
            .filter(|name| name.to_ascii_lowercase().starts_with(&lower))
            .map(|name| format!("@{name}"))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    if let Some(data) = app.state.prompt.data.as_mut() {
        data.completions = matches;
        data.completion_index = 0;
    }
}

/// Confirmation text after sending an agent message, naming recipients when directed.
fn sent_confirmation(body: &str) -> String {
    let mentions = crate::threads::messages::parse_mentions(body);
    if mentions.is_empty() {
        "Message sent".to_owned()
    } else {
        let recipients = mentions
            .iter()
            .map(|m| format!("@{m}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("Message sent to {recipients}")
    }
}

/// Active Tab-cycling state for `@agent` completion in the message prompt.
struct CompletionCycle {
    start: usize,
    end: usize,
    matches: Vec<String>,
    index: usize,
}

/// Send an agent a message about the thread under the cursor, or else the whole PR/workspace:
/// by leaving it for `delta tui threads listen` or starting an agent (see [`route_message`]). Typing `/`
/// on an empty prompt (`@/`) opens the canned prompt picker; typing `@<prefix>` completes active
/// agent names on `Tab`.
pub(crate) fn message_agent(target: &ItemData) -> Option<Action> {
    let thread = comment_of(target).map(|(thread_id, _)| thread_id);
    let on_walkthrough_header = matches!(
        target,
        ItemData::Header(crate::item_data::SectionHeader::Walkthrough { .. })
    );
    // On the rows `i` comments from: a comment, the PR's summary, walkthrough headers, a
    // commit row, or a diff.
    if thread.is_none()
        && !matches!(target, ItemData::PrSummary | ItemData::Commit { .. })
        && !on_walkthrough_header
        && target.diff_file().is_none()
    {
        return None;
    }
    Some(Rc::new(move |app, term| {
        let Some(threads) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        if let Some(pr_state) = threads.pr()
            && pr_state.version.get().is_none()
        {
            app.display_error(NOT_THE_PRS);
            return Ok(());
        }
        let default = match thread {
            Some(_) => "Please respond to this thread",
            None => "Please respond to the comments",
        };
        let agents = Rc::new(agent_names(app, &threads));
        let agents_for_key = Rc::clone(&agents);
        let agents_for_edit = Rc::clone(&agents);
        let cycle: Rc<std::cell::RefCell<Option<CompletionCycle>>> =
            Rc::new(std::cell::RefCell::new(None));
        let cycle_for_key = Rc::clone(&cycle);
        let cycle_for_edit = Rc::clone(&cycle);
        let just_completed = Rc::new(std::cell::Cell::new(false));
        let just_completed_for_key = Rc::clone(&just_completed);
        let just_completed_for_edit = Rc::clone(&just_completed);
        let open_picker = Rc::new(std::cell::Cell::new(false));
        let picker_flag = Rc::clone(&open_picker);
        let body = match app.prompt(
            term,
            &PromptParams {
                prompt: "Send message".into(),
                create_default_value: Box::new(move |_| Some(default.to_owned())),
                history: Some(HistoryKind::AgentMessage),
                on_key: Some(Box::new(move |app, key| {
                    if app.state.prompt.state.value.is_empty()
                        && key.code == crossterm::event::KeyCode::Char('/')
                        && matches!(
                            key.modifiers,
                            crossterm::event::KeyModifiers::NONE
                                | crossterm::event::KeyModifiers::SHIFT
                        )
                    {
                        picker_flag.set(true);
                        app.state.prompt.state.status = crate::text_input::Status::Aborted;
                        return KeyUse::Taken;
                    }
                    if matches!(
                        key.code,
                        crossterm::event::KeyCode::Tab | crossterm::event::KeyCode::BackTab
                    ) && !agents_for_key.is_empty()
                    {
                        let backward = key.code == crossterm::event::KeyCode::BackTab;
                        let cur_pos = app.state.prompt.state.position();
                        let cur_byte = app
                            .state
                            .prompt
                            .state
                            .value
                            .char_indices()
                            .nth(cur_pos)
                            .map_or(app.state.prompt.state.value.len(), |(b, _)| b);
                        let mut cycle_ref = cycle_for_key.borrow_mut();
                        if let Some(ref mut state) = *cycle_ref
                            && cur_byte == state.end
                            && !state.matches.is_empty()
                        {
                            state.index = if backward {
                                (state.index + state.matches.len() - 1) % state.matches.len()
                            } else {
                                (state.index + 1) % state.matches.len()
                            };
                            let replacement = format!("{} ", state.matches[state.index]);
                            app.state
                                .prompt
                                .state
                                .value
                                .replace_range(state.start..state.end, &replacement);
                            state.end = state.start + replacement.len();
                            let new_char_pos =
                                app.state.prompt.state.value[..state.end].chars().count();
                            app.state.prompt.state.move_to(new_char_pos);
                            if let Some(data) = app.state.prompt.data.as_mut() {
                                data.completion_index = state.index;
                            }
                            just_completed_for_key.set(true);
                            return KeyUse::Taken;
                        }
                        if let Some((at_byte, cursor_byte, prefix)) =
                            mention_prefix_at_cursor(&app.state.prompt.state.value, cur_pos)
                        {
                            let lower = prefix.to_ascii_lowercase();
                            let matches: Vec<String> = agents_for_key
                                .iter()
                                .filter(|name| name.to_ascii_lowercase().starts_with(&lower))
                                .map(|name| format!("@{name}"))
                                .collect();
                            if !matches.is_empty() {
                                let index = if backward { matches.len() - 1 } else { 0 };
                                let replacement = format!("{} ", matches[index]);
                                app.state
                                    .prompt
                                    .state
                                    .value
                                    .replace_range(at_byte..cursor_byte, &replacement);
                                let new_end = at_byte + replacement.len();
                                let new_char_pos =
                                    app.state.prompt.state.value[..new_end].chars().count();
                                app.state.prompt.state.move_to(new_char_pos);
                                if matches.len() > 1 {
                                    if let Some(data) = app.state.prompt.data.as_mut() {
                                        data.completions = matches.clone();
                                        data.completion_index = index;
                                    }
                                    *cycle_ref = Some(CompletionCycle {
                                        start: at_byte,
                                        end: new_end,
                                        matches,
                                        index,
                                    });
                                } else {
                                    if let Some(data) = app.state.prompt.data.as_mut() {
                                        data.completions.clear();
                                        data.completion_index = 0;
                                    }
                                    *cycle_ref = None;
                                }
                                just_completed_for_key.set(true);
                                return KeyUse::Taken;
                            }
                        }
                    }
                    *cycle_for_key.borrow_mut() = None;
                    KeyUse::Typed
                })),
                on_edit: Some(Box::new(move |app, _| {
                    if just_completed_for_edit.replace(false) {
                        return;
                    }
                    *cycle_for_edit.borrow_mut() = None;
                    update_mention_completions(app, &agents_for_edit);
                })),
                ..Default::default()
            },
        ) {
            Ok(body) => body,
            Err(Error::PromptAborted) if open_picker.get() => {
                return pick_and_send_prompt(app, term);
            }
            Err(Error::PromptAborted) => return Ok(()),
            Err(e) => return Err(e),
        };
        let (to_send, about, sender) = (body.clone(), thread.clone(), Rc::clone(&threads));
        let routed: Routed = Rc::new(move |app, _term, route| {
            send_message(app, &sender, &to_send, about.as_deref(), route, None)?;
            app.screen_mut().redecorate();
            app.display_info(sent_confirmation(&to_send));
            Ok(())
        });
        route_message(app, term, &threads, &body, thread.as_deref(), routed)
    }))
}

/// Cancel a running `send-message-command`, or agent delta tui started, for the thread under the cursor (or the current view).
pub(crate) fn cancel_agent(target: &ItemData) -> Option<Action> {
    let thread = comment_of(target).map(|(thread_id, _)| thread_id);
    Some(Rc::new(move |app, _term| {
        let current_threads = app.screen().threads().cloned();
        let target_running = if let Some(tid) = thread.as_deref() {
            app.state
                .running_messages
                .iter()
                .rev()
                .find(|r| r.message.thread_id.as_deref() == Some(tid))
        } else {
            None
        }
        .or_else(|| {
            current_threads.as_ref().and_then(|ct| {
                app.state
                    .running_messages
                    .iter()
                    .rev()
                    .find(|r| Rc::ptr_eq(&r.threads, ct))
            })
        });
        if let Some(running) = target_running {
            running.message.spawned.cancel();
            app.display_info("Cancelling agent...");
        }
        Ok(())
    }))
}

pub(crate) fn show_on_github(target: &ItemData) -> Option<Action> {
    if let ItemData::PrSummary | ItemData::PrBodyHeader | ItemData::PrBodyLine { .. } = target {
        return Some(Rc::new(|app, _term| {
            let Some(threads) = app.screen().threads().cloned() else {
                app.display_error(NO_REVIEW);
                return Ok(());
            };
            let Some(pr) = threads.pr() else {
                app.display_error(NO_REVIEW);
                return Ok(());
            };
            match pr.local.url() {
                Some(url) => app.state.github.open(&url),
                None => {
                    app.display_error(PR_NOT_ON_GITHUB);
                    Ok(())
                }
            }
        }));
    }
    if let ItemData::ReviewThread { url, .. } | ItemData::ReviewComment { url, .. } = target {
        let url = url.clone();
        return Some(Rc::new(move |app, _term| match &url {
            Some(url) => app.state.github.open(url),
            None => {
                app.display_error(NOT_ON_GITHUB);
                Ok(())
            }
        }));
    }
    let (diff, file_i) = target.diff_file()?;
    let path = pr::file_path(diff, file_i);
    let line = line_of(target);
    Some(Rc::new(move |app, _term| {
        let Some(threads) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        let Some(pr) = threads.pr() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        match pr.local.file_url(&path, line) {
            Some(url) => app.state.github.open(&url),
            None => {
                app.display_error(NOT_ON_GITHUB);
                Ok(())
            }
        }
    }))
}

/// The line of a hunk or line to open on GitHub: a hunk's first change, or the
/// line itself.
fn line_of(target: &ItemData) -> Option<(Side, u32)> {
    let (diff, file_i, hunk_i, line_i) = hunk_line_of(target)?;
    let removed = diff
        .hunk_content(file_i, hunk_i)
        .lines()
        .nth(line_i)
        .is_some_and(|line| line.starts_with('-'));
    Some(if removed {
        (
            Side::Old,
            diff.hunk_line_old_file_num(file_i, hunk_i, line_i),
        )
    } else {
        (
            Side::New,
            diff.hunk_line_new_file_num(file_i, hunk_i, line_i),
        )
    })
}

/// The text of the line [`line_of`] finds, without the diff's `+`, `-` or ` `.
fn line_text_of(target: &ItemData) -> Option<String> {
    let (diff, file_i, hunk_i, line_i) = hunk_line_of(target)?;
    let content = diff.hunk_content(file_i, hunk_i);
    let line = content.lines().nth(line_i)?;
    Some(line.get(1..).unwrap_or_default().to_owned())
}

/// The hunk line [`line_of`] finds: its diff, file, hunk, and index in the hunk's content.
fn hunk_line_of(target: &ItemData) -> Option<(&Rc<Diff>, usize, usize, usize)> {
    Some(match target {
        ItemData::Hunk {
            diff,
            file_i,
            hunk_i,
        } => {
            let line_i = diff
                .hunk_content(*file_i, *hunk_i)
                .lines()
                .position(|line| line.starts_with('+') || line.starts_with('-'))?;
            (diff, *file_i, *hunk_i, line_i)
        }
        ItemData::HunkLine {
            diff,
            file_i,
            hunk_i,
            line_i,
            line_indices,
            ..
        } => {
            // A side-by-side row of a removed line and an added line is the added line's.
            let content = diff.hunk_content(*file_i, *hunk_i);
            let added = line_indices.iter().copied().find(|&i| {
                content
                    .lines()
                    .nth(i)
                    .is_some_and(|line| line.starts_with('+'))
            });
            (diff, *file_i, *hunk_i, added.unwrap_or(*line_i))
        }
        _ => return None,
    })
}

/// Whether `path` has unstaged working-tree edits (so its staged index version differs from the
/// file on disk).
fn has_unstaged_changes(repo: &git2::Repository, path: &str) -> bool {
    repo.status_file(std::path::Path::new(path)).is_ok_and(|s| {
        s.intersects(
            git2::Status::WT_MODIFIED
                | git2::Status::WT_DELETED
                | git2::Status::WT_TYPECHANGE
                | git2::Status::WT_RENAMED,
        )
    })
}

/// Write a comment in a box in the diff: on a thread, a reply in it, whoever wrote its comments;
/// on a diff line, a new comment on it. On the box, or anywhere while it holds text, go back to it,
/// rather than lose what was written. `e` edits a comment (see [`edit_comment`]).
///
/// With `with_line_text`, a new comment on a line starts with the line's text, for the user to
/// edit into what the line should say; it is offered only on a line.
pub(crate) fn write_comment(target: &ItemData, with_line_text: bool) -> Option<Action> {
    let line_text = if with_line_text {
        Some(line_text_of(target)?)
    } else {
        None
    };
    let new_target = match target {
        ItemData::ReviewThread { thread_id, .. } | ItemData::ReviewComment { thread_id, .. } => {
            Some(EditorTarget::Reply {
                thread_id: thread_id.clone(),
            })
        }
        ItemData::CommentEditor { .. } => None,
        // The PR's summary has no line to comment on, but from it `i` goes back to a box
        // being written, as from a file's row.
        ItemData::PrSummary => Some(EditorTarget::Review),
        ItemData::PrBodyHeader => Some(EditorTarget::PrBody { line: None }),
        ItemData::PrBodyLine { line } => Some(EditorTarget::PrBody { line: Some(*line) }),
        ItemData::Header(crate::item_data::SectionHeader::Walkthrough {
            chapter_id,
            step,
            label,
        }) => Some(EditorTarget::Walkthrough {
            chapter_id: chapter_id.clone(),
            step: *step,
            label: label.clone(),
        }),
        ItemData::Delta { diff, file_i, .. } => Some(EditorTarget::File {
            path: pr::file_path(diff, *file_i),
        }),
        ItemData::Commit { oid, .. } => Some(EditorTarget::Commit { oid: oid.clone() }),
        _ => {
            let (diff, file_i) = target.diff_file()?;
            line_of(target).map(|line| EditorTarget::Line {
                path: pr::file_path(diff, file_i),
                line,
            })
        }
    };
    let staged_path = target
        .diff_file()
        .filter(|(diff, _)| diff.diff_type == crate::git::diff::DiffType::IndexToTree)
        .map(|(diff, file_i)| pr::file_path(diff, file_i));
    Some(Rc::new(move |app, term| {
        let Some(pr) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        let Some(target) = new_target.clone() else {
            app.display_error(
                "Nothing to comment on here: i comments on a diff line, or replies to a thread",
            );
            return Ok(());
        };
        let target = if pr.commits_only {
            match target {
                EditorTarget::Commit { .. } | EditorTarget::Reply { .. } => target,
                EditorTarget::Line { path, line } => {
                    let Some(oid) = app.screen().enclosing_commit_oid() else {
                        app.display_error(
                            "Nothing to comment on here: press i on a commit, file, or diff line",
                        );
                        return Ok(());
                    };
                    EditorTarget::CommitLine { oid, path, line }
                }
                EditorTarget::File { path } => {
                    let Some(oid) = app.screen().enclosing_commit_oid() else {
                        app.display_error(
                            "Nothing to comment on here: press i on a commit, file, or diff line",
                        );
                        return Ok(());
                    };
                    EditorTarget::CommitFile { oid, path }
                }
                _ => {
                    app.display_error(
                        "Nothing to comment on here: press i on a commit, file, or diff line",
                    );
                    return Ok(());
                }
            }
        } else {
            target
        };
        if pr.workspace().is_some() {
            if let Some(path) = &staged_path
                && app
                    .state
                    .repo()
                    .is_ok_and(|repo| has_unstaged_changes(&repo, path))
            {
                app.display_error(
                    "File has unstaged changes: comment in Unstaged changes or press . to open the file",
                );
                return Ok(());
            }
            if matches!(
                target,
                EditorTarget::Line {
                    line: (Side::Old, _),
                    ..
                }
            ) {
                app.display_error(
                    "Can't comment on a deleted line: comment on an added or context line, or on the file header",
                );
                return Ok(());
            }
        }
        confirm_finished_pr(app, term, &pr)?;
        let original = line_text.clone().unwrap_or_default();
        let mut text = TextArea::default();
        text.insert_str(&original);
        *pr.editor.borrow_mut() = Some(CommentEditor {
            target,
            text,
            original,
            width: 0,
            origin: app.screen().get_selected_item().id,
        });
        show_editor(app);
        Ok(())
    }))
}

/// Edit, in a box in the diff, the comment under the cursor, if it is one the user can change:
/// theirs in a draft review, or their own on GitHub.
pub(crate) fn edit_comment(target: &ItemData) -> Option<Action> {
    let (thread_id, comment_id) = comment_of(target)?;
    Some(Rc::new(move |app, term| {
        let Some(pr) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        let Some(comment) = pr.comment(&thread_id, &comment_id) else {
            app.display_error("The comment has been deleted");
            return Ok(());
        };
        if !comment.editable {
            app.display_error("Only your own comments can be edited");
            return Ok(());
        }
        confirm_finished_pr(app, term, &pr)?;
        let mut text = TextArea::default();
        text.insert_str(&comment.body);
        *pr.editor.borrow_mut() = Some(CommentEditor {
            target: EditorTarget::Edit {
                thread_id: thread_id.clone(),
                comment_id: comment_id.clone(),
            },
            text,
            original: comment.body.clone(),
            width: 0,
            origin: app.screen().get_selected_item().id,
        });
        show_editor(app);
        Ok(())
    }))
}

/// Unless the user has said so already while delta runs, ask before they start writing on a PR
/// that is merged or closed, as comments there are seldom read. The PR's state is as GitHub last
/// said, which opening the PR asks; with none known, nothing is asked.
fn confirm_finished_pr(app: &mut App, term: &mut Term, pr: &OpenThreads) -> Res<()> {
    let Some((number, state)) = finished(pr) else {
        return Ok(());
    };
    if app.state.commenting_on_finished_prs.contains(&number) {
        return Ok(());
    }
    app.confirm_default_yes(term, format!("#{number} is {state}: comment on it anyway?"))?;
    app.state.commenting_on_finished_prs.insert(number);
    Ok(())
}

/// Say that the PR is merged or closed, if it is, as GitHub last said, unless a message has said
/// so already while delta runs.
fn tell_finished_pr(app: &mut App, pr: &OpenThreads) {
    if let Some((number, state)) = finished(pr)
        && app.state.told_finished_prs.insert(number)
    {
        app.display_info(format!("#{number} is {state}."));
    }
}

/// The PR's number on GitHub, and whether it is "merged" or "closed", if it is either, as GitHub
/// last said.
fn finished(pr: &OpenThreads) -> Option<(u64, &'static str)> {
    let github_pr = pr.local()?.linked_pr()?;
    match github_pr.state {
        GitHubPrState::Open => None,
        GitHubPrState::Merged => Some((github_pr.number, "merged")),
        GitHubPrState::Closed => Some((github_pr.number, "closed")),
    }
}

/// What to ask before changing a comment others can see.
const PUBLIC_EDIT: &str = "This comment is public on GitHub: change it there?";
const PUBLIC_DELETE: &str = "This comment is public on GitHub: delete it there?";

/// Delete a comment, once the user confirms: one in a submitted review, which others can see, as
/// such. On a thread's first comment, this may delete the whole thread (on a commit thread,
/// dismissing it), or refuse, which is said before asking anything ([`ThreadsOf::deletion`]).
pub(crate) fn delete_comment(thread_id: String, comment_id: String) -> Action {
    Rc::new(move |app, term| {
        app.take_github_answer(true)?;
        let Some(pr) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        if let Deletion::Thread { comments } = pr.of.deletion(&thread_id, &comment_id)? {
            let commit = pr.is_commit_thread(&thread_id);
            let unattached = pr.is_unattached_commit(&thread_id);
            let (verb, kind) = match (commit, unattached) {
                (true, true) => ("Dismiss", "unattached thread"),
                (true, false) => ("Dismiss", "thread"),
                _ => ("Delete", "thread"),
            };
            let prompt = if comments > 1 {
                format!("{verb} {kind} ({comments} comments)?")
            } else {
                format!("{verb} {kind}?")
            };
            app.confirm(term, prompt)?;
            pr.of.delete_thread(&thread_id)?;
            pr.reread_threads()?;
            app.screen_mut().redecorate();
            app.display_info(match (commit, unattached) {
                (true, true) => "Unattached thread dismissed",
                (true, false) => "Thread dismissed",
                _ => "Thread deleted",
            });
            return Ok(());
        }
        let public = pr
            .comment(&thread_id, &comment_id)
            .is_some_and(|c| c.submitted);
        let consent = if public {
            app.confirm(term, PUBLIC_DELETE)?;
            Consent::Publish
        } else {
            app.confirm(term, "Really delete the comment?")?;
            Consent::Private
        };
        let message = pr.of.delete_comment(&thread_id, &comment_id, consent)?;
        pr.reread_threads()?;
        app.screen_mut().redecorate();
        app.display_info(message);
        Ok(())
    })
}

/// Reattach a commit thread to a commit chosen from the commits currently on screen.
pub(crate) fn reattach_commit_thread(thread_id: String) -> Action {
    Rc::new(move |app, term| {
        let Some(threads) = app.screen().threads().cloned() else {
            app.display_error(NO_REVIEW);
            return Ok(());
        };
        if threads.workspace().is_none() || !threads.is_commit_thread(&thread_id) {
            app.display_error("Only commit threads can be reattached");
            return Ok(());
        }
        let commits: Vec<Choice> = app
            .screen()
            .items()
            .iter()
            .filter_map(|item| match &item.data {
                ItemData::Commit {
                    oid,
                    short_id,
                    summary,
                    ..
                } => Some(Choice::new(format!("{short_id} {summary}"), oid.clone())),
                _ => None,
            })
            .collect();
        if commits.is_empty() {
            app.display_error("No commits on screen to reattach to");
            return Ok(());
        }
        let thread_id = thread_id.clone();
        crate::pipeline_app::choose(
            app,
            term,
            "Reattach thread to commit",
            commits,
            false,
            Rc::new(move |app, _term, chosen| {
                let Some(ws) = threads.workspace() else {
                    return Err(Error::Threads(
                        "Only commit threads can be reattached".to_owned(),
                    ));
                };
                let repo = app.state.repo()?;
                let msg = ws.reattach_commit_thread(&thread_id, &repo, &chosen)?;
                threads.reread_threads()?;
                app.screen_mut().redecorate();
                app.display_info(msg);
                Ok(())
            }),
        )
    })
}

/// The thread and comment a comment's row is of.
pub(crate) fn comment_of(target: &ItemData) -> Option<(String, String)> {
    match target {
        ItemData::ReviewThread {
            thread_id,
            comment_id,
            ..
        }
        | ItemData::ReviewComment {
            thread_id,
            comment_id,
            ..
        } => Some((thread_id.clone(), comment_id.clone())),
        _ => None,
    }
}

/// Whether keys go to a comment box on the screen.
pub(crate) fn editor_has_focus(app: &App) -> bool {
    app.screen()
        .threads()
        .is_some_and(|t| t.editor.borrow().is_some())
}

/// Placeholder ops for `comment_editor.*` bindings, handled directly by [`handle_editor_key`]
/// while the comment box has focus.
pub(crate) fn comment_submit() -> Option<Action> {
    None
}

pub(crate) fn comment_newline() -> Option<Action> {
    None
}

pub(crate) fn comment_submit_and_message() -> Option<Action> {
    None
}

/// Edit the comment box that has focus as `key` says, or leave it: a box with nothing written in
/// it goes when left.
pub(crate) fn handle_editor_key(app: &mut App, term: &mut Term, key: KeyEvent) -> Res<()> {
    let Some(pr) = app.screen().threads().cloned() else {
        return Ok(());
    };
    let bound_op = app
        .state
        .config
        .bindings
        .match_bindings(
            &crate::menu::Menu::CommentEditor,
            &[(key.modifiers, key.code)],
        )
        .map(|b| b.op.clone())
        .next();
    match bound_op {
        Some(crate::ops::Op::CommentSubmitAndMessage) => return post_comment(app, term, true),
        Some(crate::ops::Op::CommentSubmit) => return post_comment(app, term, false),
        Some(crate::ops::Op::CommentNewline) => {
            if let Some(editor) = pr.editor.borrow_mut().as_mut() {
                editor.text.insert_str("\n");
            }
            show_editor(app);
            return Ok(());
        }
        _ => {}
    }
    let (outcome, modified) = {
        let mut slot = pr.editor.borrow_mut();
        let Some(editor) = slot.as_mut() else {
            return Ok(());
        };
        let width = editor.width;
        let outcome = editor.text.handle_key(key, width);
        let modified = editor.text.value() != editor.original;
        (outcome, modified)
    };
    match outcome {
        Outcome::Edited | Outcome::Moved => show_editor(app),
        Outcome::Leave => {
            if modified {
                match app.confirm(term, "Discard unsaved comment?") {
                    Ok(()) => {}
                    Err(Error::PromptAborted) => return Ok(()),
                    Err(e) => return Err(e),
                }
            }
            let origin = pr.editor.borrow_mut().take().map(|editor| editor.origin);
            let screen = app.screen_mut();
            screen.redecorate();
            if let Some(origin) = origin {
                screen.select_item_revealing_in_view(|item| item.id == origin);
            }
        }
        Outcome::Submit => post_comment(app, term, false)?,
        Outcome::SubmitAndMessage => post_comment(app, term, true)?,
        Outcome::Ignored => {}
    }
    Ok(())
}

/// Post the comment being written, as a reply to its thread or on its line, and read the threads
/// again to show it, with the box gone. When `and_message` is true, also send the default agent
/// message for the thread. What was written is kept if it is not posted.
fn post_comment(app: &mut App, term: &mut Term, and_message: bool) -> Res<()> {
    app.take_github_answer(true)?;
    let Some(pr) = app.screen().threads().cloned() else {
        return Ok(());
    };
    let Some((target, body)) = pr
        .editor
        .borrow()
        .as_ref()
        .map(|editor| (editor.target.clone(), editor.text.value().to_owned()))
    else {
        return Ok(());
    };
    if body.trim().is_empty() {
        app.display_error("Nothing to post");
        return Ok(());
    }
    // A comment in a submitted review is public: changing it is asked first.
    let consent = match &target {
        EditorTarget::Edit {
            thread_id,
            comment_id,
        } if pr
            .comment(thread_id, comment_id)
            .is_some_and(|c| c.submitted) =>
        {
            app.confirm(term, PUBLIC_EDIT)?;
            Consent::Publish
        }
        _ => Consent::Private,
    };
    let and_message = and_message
        && match &pr.of {
            ThreadsOf::Workspace(_) => true,
            ThreadsOf::Review(state) => state.version.get().is_some(),
        };
    if !and_message {
        let written = save_and_close_box(app, &pr, &target, &body, consent)?;
        select_saved_comment(app, &written);
        app.display_info(written.status);
        return Ok(());
    }
    let msg_body = crate::threads::messages::respond_to_thread_message(&body);
    let thread = match &target {
        EditorTarget::Reply { thread_id } | EditorTarget::Edit { thread_id, .. } => {
            Some(thread_id.clone())
        }
        _ => None,
    };
    let (threads, message) = (Rc::clone(&pr), msg_body.clone());
    // The comment is saved only then, so that the box stays if a mention has to be added, or no
    // session is chosen.
    let routed: Routed = Rc::new(move |app, _term, route| {
        let written = save_and_close_box(app, &threads, &target, &body, consent)?;
        // A new comment written to an agent is local-only: `p` moves it to the draft review.
        let status = if let Some(local) = threads.local()
            && !matches!(target, EditorTarget::Edit { .. })
            && threads
                .comment(&written.thread, &written.comment)
                .is_some_and(|c| !c.local_only)
        {
            local.move_comment(&written.comment, true)?;
            threads.reread_threads()?;
            crate::threads::store::ADDED_LOCAL
        } else {
            written.status.as_str()
        };
        send_message(app, &threads, &message, Some(&written.thread), route, None)?;
        select_saved_comment(app, &written);
        app.display_info(format!("{status}; message sent"));
        Ok(())
    });
    route_message(app, term, &pr, &msg_body, thread.as_deref(), routed)
}

/// Save the comment written in the box, as [`save`] does, and close the box.
fn save_and_close_box(
    app: &App,
    threads: &OpenThreads,
    target: &EditorTarget,
    body: &str,
    consent: Consent,
) -> Res<Written> {
    let written = save(app, threads, target, body, consent)?;
    *threads.editor.borrow_mut() = None;
    threads.reread_threads()?;
    Ok(written)
}

/// Save `body`, written in a box for `target`, in `threads`, with `consent` to change a comment
/// others can see.
fn save(
    app: &App,
    threads: &OpenThreads,
    target: &EditorTarget,
    body: &str,
    consent: Consent,
) -> Res<Written> {
    use crate::threads::workspace::commit_metadata;
    let local_only = |what: &str| {
        Err(Error::LocalPr(format!(
            "{what} comments are only supported on local PRs"
        )))
    };
    let workspace_only = |what: &str| {
        Err(Error::Threads(format!(
            "{what} comments are only supported in workspace views"
        )))
    };
    match (&threads.of, target) {
        (
            of,
            EditorTarget::Edit {
                thread_id,
                comment_id,
            },
        ) => Ok(Written {
            status: of
                .edit_comment(thread_id, comment_id, body, consent)?
                .to_owned(),
            thread: thread_id.clone(),
            comment: comment_id.clone(),
        }),
        (ThreadsOf::Workspace(ws), EditorTarget::Reply { thread_id }) => {
            ws.add_reply(thread_id, body)
        }
        (ThreadsOf::Review(pr), EditorTarget::Reply { thread_id }) => {
            pr.local.add_reply(thread_id, body)
        }
        (ThreadsOf::Workspace(_), EditorTarget::Line { line: (Side::Old, _), .. }) => {
            Err(Error::Threads(
                "Can't comment on a deleted line here: comment on an added or context line, or on the file header"
                    .to_owned(),
            ))
        }
        (
            ThreadsOf::Workspace(ws),
            EditorTarget::Line {
                path,
                line: (Side::New, line),
            },
        ) => ws.start_thread(path, *line, body),
        (ThreadsOf::Review(pr), EditorTarget::Line { path, line }) => {
            pr.local.start_line_thread(path, *line, body)
        }
        (ThreadsOf::Workspace(ws), EditorTarget::File { path }) => ws.add_file_comment(path, body),
        (ThreadsOf::Review(pr), EditorTarget::File { path }) => {
            pr.local.start_file_thread(path, body)
        }
        (ThreadsOf::Workspace(ws), EditorTarget::Review) => ws.add_review_comment(body),
        (ThreadsOf::Review(pr), EditorTarget::Review) => pr.local.start_review_thread(body),
        (
            ThreadsOf::Review(pr),
            EditorTarget::Walkthrough {
                chapter_id, step, ..
            },
        ) => pr.local.start_walkthrough_thread(chapter_id, *step, body),
        (ThreadsOf::Workspace(_), EditorTarget::Walkthrough { .. }) => local_only("Walkthrough"),
        (ThreadsOf::Review(pr), EditorTarget::PrBody { line }) => {
            pr.local.start_pr_body_thread(*line, body)
        }
        (ThreadsOf::Workspace(_), EditorTarget::PrBody { .. }) => local_only("PR description"),
        (ThreadsOf::Workspace(ws), EditorTarget::Commit { oid }) => {
            let repo = app.state.repo()?;
            let (oid, patch_id, subject) = commit_metadata(&repo, oid)?;
            ws.add_commit_comment(&oid, &patch_id, &subject, body)
        }
        (ThreadsOf::Workspace(ws), EditorTarget::CommitLine { oid, path, line }) => {
            let repo = app.state.repo()?;
            let (oid, patch_id, subject) = commit_metadata(&repo, oid)?;
            ws.add_commit_line_comment(&repo, &oid, &patch_id, &subject, path, *line, body)
        }
        (ThreadsOf::Workspace(ws), EditorTarget::CommitFile { oid, path }) => {
            let repo = app.state.repo()?;
            let (oid, patch_id, subject) = commit_metadata(&repo, oid)?;
            ws.add_commit_file_comment(&oid, &patch_id, &subject, path, body)
        }
        (ThreadsOf::Review(_), EditorTarget::Commit { .. }) => workspace_only("Commit"),
        (
            ThreadsOf::Review(_),
            EditorTarget::CommitLine { .. } | EditorTarget::CommitFile { .. },
        ) => workspace_only("Commit diff"),
    }
}

/// Redraw the screen without the comment box, with the cursor on the comment just saved, so that
/// keys such as `e` act on it.
fn select_saved_comment(app: &mut App, written: &Written) {
    let saved = (written.thread.clone(), written.comment.clone());
    let screen = app.screen_mut();
    screen.redecorate();
    screen.select_revealing_in_view(|data| comment_of(data).as_ref() == Some(&saved));
}

/// Insert a paste into the comment box that has focus.
pub(crate) fn paste_into_editor(app: &mut App, text: &str) {
    if let Some(pr) = app.screen().threads().cloned()
        && let Some(editor) = pr.editor.borrow_mut().as_mut()
    {
        editor.text.insert_str(text);
    }
    show_editor(app);
}

/// Draw the comment box again, with the screen's cursor on the row its text cursor is in while
/// it has focus, so that it stays in view as it grows.
fn show_editor(app: &mut App) {
    let screen = app.screen_mut();
    screen.redecorate();
    let Some(pr) = screen.threads().cloned() else {
        return;
    };
    let row = match pr.editor.borrow().as_ref() {
        Some(editor) => editor.text.cursor_at(editor.width).0,
        None => return,
    };
    screen.select_revealing_in_view(
        |data| matches!(data, ItemData::CommentEditor { row: r } if *r == row),
    );
}

#[cfg(test)]
mod visit_tests {
    use std::path::{Path, PathBuf};

    /// A drive's path loses the `\\?\` canonicalizing gives it on Windows; a network share's
    /// keeps it, as without it the path would mean something else, and any other is as it is.
    #[test]
    fn a_drives_path_loses_its_verbatim_prefix() {
        for (path, plain) in [
            (r"\\?\D:\a\notes.md", r"D:\a\notes.md"),
            (
                r"\\?\UNC\server\share\notes.md",
                r"\\?\UNC\server\share\notes.md",
            ),
            ("/a/notes.md", "/a/notes.md"),
        ] {
            assert_eq!(
                super::without_verbatim_prefix(Path::new(path)),
                PathBuf::from(plain)
            );
        }
    }
}
