//! Workspace threads: line-anchored comment threads on working-tree files under a project root
//! (a git worktree or an explicit directory). Built on [`crate::threads::store`]; always
//! local-only, with no git or GitHub dependency.

use super::{
    Comment, CommitResolutionCache, Deletion, Side, Subject, Thread, Written,
    db::{self, Target},
    messages::{About, Messages},
    store::{
        ADDED_LOCAL, Anchor, CommitAnchor, HAS_REPLIES, ImportPayload, Quote, StoredComment,
        StoredMessage, StoredThread, build_anchor, locate, markdown_of, merge_imported, new_id,
        prepare_import, quote_from_lines, replace_unfinished,
    },
};
use crate::{Res, error::Error};
use git2::Repository;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    env, fs, io,
    path::{Path, PathBuf},
};

/// Threads on working-tree files under a project root directory.
pub(crate) struct WorkspaceThreads {
    root: PathBuf,
    agent: Option<String>,
    session: Option<String>,
    /// Where the threads are stored, and the messages to agents about them.
    messages: Messages,
}

#[derive(Serialize, Deserialize)]
struct WorkspaceFile {
    root: String,
    threads: Vec<StoredThread>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    messages: Vec<StoredMessage>,
}

/// The database storing the workspace threads of `root`, and their target in it: the
/// repository's, if `root` is the root of one of its worktrees, else the database for
/// directories outside git.
fn location(root: &Path) -> (PathBuf, Target) {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let root = canonical(root);
    if let Ok(repo) = Repository::open(&root)
        && repo.workdir().map(canonical).as_deref() == Some(root.as_path())
    {
        let worktree = if repo.is_worktree() {
            repo.path()
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };
        return (
            db::repository_path(repo.commondir()),
            Target::Worktree(worktree),
        );
    }
    (
        db::directory_path(),
        Target::Directory(root.to_string_lossy().into_owned()),
    )
}

/// The database storing the workspace threads of `root`.
pub(crate) fn store_path_for_root(root: &Path) -> PathBuf {
    location(root).0
}

/// The directory delta stored workspace threads in, as JSON files, before it used SQLite:
/// `DELTA_THREADS_DIR`, or `$XDG_DATA_HOME/delta/threads`, or `~/.local/share/delta/threads`.
fn old_threads_dir() -> PathBuf {
    if let Some(dir) = env::var_os("DELTA_THREADS_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    db::data_dir().join("threads")
}

/// The JSON file delta stored the workspace threads of `root` in before it used SQLite: named by
/// the root's directory name and a hash of its path.
fn old_json_path(root: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let hash = Sha256::digest(canonical.to_string_lossy().as_bytes());
    let hex: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    let name: String = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let prefix = if name.is_empty() { "workspace" } else { &name };
    old_threads_dir().join(format!("{prefix}-{hex}.json"))
}

/// The old JSON files of the workspace threads that belong in the database at `database`, with
/// the target each belongs to there. For a repository's database, those of its worktrees; for the
/// database for directories outside git, those of directories that are no worktree's root.
fn old_json_files(database: &Path) -> Res<Vec<(PathBuf, Target)>> {
    if database == db::directory_path() {
        let dir = old_threads_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => {
                return Err(Error::Threads(format!(
                    "Couldn't read {}: {e}",
                    dir.display()
                )));
            }
        };
        let mut files = vec![];
        for entry in entries {
            let path = entry
                .map_err(|e| Error::Threads(format!("Couldn't read {}: {e}", dir.display())))?
                .path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let file = read_old_json(&path)?;
            if let (database, Target::Directory(dir)) = location(Path::new(&file.root))
                && database == db::directory_path()
            {
                files.push((path, Target::Directory(dir)));
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        return Ok(files);
    }
    let common_dir = database
        .parent()
        .and_then(Path::parent)
        .expect("a repository's database is in its git directory");
    let Ok(repo) = Repository::open(common_dir) else {
        return Ok(vec![]);
    };
    let mut roots = vec![];
    if let Some(workdir) = repo.workdir() {
        roots.push((workdir.to_path_buf(), String::new()));
    }
    let fail = |e: git2::Error| {
        Error::Threads(format!(
            "Couldn't list the worktrees of {}: {e}",
            common_dir.display()
        ))
    };
    for name in repo.worktrees().map_err(fail)?.iter().flatten() {
        let worktree = repo.find_worktree(name).map_err(fail)?;
        roots.push((worktree.path().to_path_buf(), name.to_owned()));
    }
    Ok(roots
        .into_iter()
        .map(|(root, worktree)| (old_json_path(&root), Target::Worktree(worktree)))
        .filter(|(path, _)| path.exists())
        .collect())
}

fn read_old_json(path: &Path) -> Res<WorkspaceFile> {
    let text = fs::read_to_string(path)
        .map_err(|e| Error::Threads(format!("Couldn't read {}: {e}", path.display())))?;
    serde_json::from_str(&text)
        .map_err(|e| Error::Threads(format!("Couldn't read {}: {e}", path.display())))
}

/// Whether there are old JSON files of workspace threads that belong in the database at
/// `database`.
pub(crate) fn old_json_exists(database: &Path) -> Res<bool> {
    Ok(!old_json_files(database)?.is_empty())
}

/// Take into the new database that will be at `database` the workspace threads in the old JSON
/// files that belong in it, leaving the files as they are.
pub(crate) fn take_in_old_json(tx: &rusqlite::Transaction, database: &Path) -> Res<()> {
    for (path, target) in old_json_files(database)? {
        let file = read_old_json(&path)?;
        let sql = |e| {
            Error::Threads(format!(
                "Couldn't take {} into {}: {e}",
                path.display(),
                database.display()
            ))
        };
        let id = target.id_or_insert(tx).map_err(sql)?;
        db::save_threads(tx, id, &file.threads).map_err(sql)?;
        db::save_messages(tx, id, &file.messages).map_err(sql)?;
    }
    Ok(())
}

/// What is recorded of the workspace threads of `root`, as JSON.
#[cfg(test)]
pub(crate) fn recorded_json(root: &Path) -> serde_json::Value {
    let threads = WorkspaceThreads::new(root.to_path_buf(), None).unwrap();
    let stored = threads.messages.read().unwrap();
    serde_json::to_value(WorkspaceFile {
        root: threads.root.to_string_lossy().into_owned(),
        threads: stored.threads,
        messages: stored.messages,
    })
    .unwrap()
}

/// Author name for workspace comments: git `user.name` if available, else `$USER` / `"user"`.
fn workspace_reviewer(repo: Option<&Repository>) -> String {
    if let Some(repo) = repo
        && let Ok(name) = crate::pr::local::reviewer(repo)
    {
        return name;
    }
    if let Ok(config) = git2::Config::open_default()
        && let Ok(name) = config.get_string("user.name")
    {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    env::var("USER")
        .or_else(|_| env::var("USERNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "user".to_owned())
}

impl WorkspaceThreads {
    /// Open workspace threads for `root`. When `repo` is given, `root` is treated as a git
    /// worktree so CLI hints use `--workspace` and git `user.name` / branch are used.
    pub fn new(root: PathBuf, repo: Option<&Repository>) -> Res<Self> {
        let root = root.canonicalize().unwrap_or(root);
        let (path, target) = location(&root);
        let about = About::Workspace {
            root: root.clone(),
            common_dir: repo.map(|r| r.commondir().to_owned()),
            branch: repo.and_then(|r| crate::pr::local::current_branch(r).ok()),
        };
        Ok(Self {
            root,
            agent: None,
            session: None,
            messages: Messages::new(path, target, workspace_reviewer(repo), about),
        })
    }

    /// Open workspace threads for the working tree of `repo`.
    pub fn for_repo(repo: &Repository) -> Res<Self> {
        let workdir = repo.workdir().ok_or(Error::NoRepoWorkdir)?;
        Self::new(workdir.to_path_buf(), Some(repo))
    }

    pub fn with_agent(mut self, agent: Option<String>, session: Option<String>) -> Self {
        self.agent = agent;
        self.session = session;
        self
    }

    /// The project root the threads are in.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The messages to agents about the threads.
    pub fn messages(&self) -> &Messages {
        &self.messages
    }

    fn file_lines(&self, path: &str) -> Res<Vec<String>> {
        match fs::read(self.root.join(path)) {
            Ok(bytes) => Ok(String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_owned)
                .collect()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(Error::Threads(format!("Couldn't read {path}: {e}"))),
        }
    }

    fn new_comment(&self, body: &str, unfinished: bool) -> StoredComment {
        StoredComment {
            id: new_id(),
            review: None,
            author: self.messages.reviewer().to_owned(),
            agent: self.agent.clone(),
            session: self.session.clone(),
            body: body.to_owned(),
            created_at: chrono::Local::now().fixed_offset(),
            github: None,
            url: None,
            posting_since: None,
            reactions: vec![],
            unfinished,
        }
    }

    /// Whether `line` exists in `path` under `self.root`.
    pub fn has_line(&self, path: &str, line: u32) -> Res<bool> {
        let lines = self.file_lines(path)?;
        Ok(line >= 1 && line as usize <= lines.len())
    }

    /// Start a thread on `anchor`, about `subject`, with the comment `body`.
    fn start(&self, anchor: Anchor, subject: Subject, body: &str) -> Res<Written> {
        let comment = self.new_comment(body, false);
        let written = Written {
            status: ADDED_LOCAL.to_owned(),
            thread: new_id(),
            comment: comment.id.clone(),
        };
        let thread = StoredThread {
            id: written.thread.clone(),
            anchor,
            subject,
            resolved: false,
            github: None,
            comments: vec![comment],
        };
        self.messages.update(|file| file.threads.push(thread))?;
        Ok(written)
    }

    /// An anchor on no line: on the file at `path`, or with none, on the whole workspace, or on
    /// the commit `commit_anchor` is for.
    fn anchor_on(path: &str, commit_anchor: Option<CommitAnchor>) -> Anchor {
        Anchor {
            path: path.to_owned(),
            side: Side::New,
            line: 0,
            start_line: None,
            commit: commit_anchor
                .as_ref()
                .map(|c| c.oid.clone())
                .unwrap_or_default(),
            text: vec![],
            before: vec![],
            after: vec![],
            commit_anchor,
        }
    }

    /// Start a thread on `path`'s `line` with the comment `body`.
    pub fn start_thread(&self, path: &str, line: u32, body: &str) -> Res<Written> {
        let lines = self.file_lines(path)?;
        let anchor = build_anchor(&lines, path, Side::New, line, String::new());
        self.start(anchor, Subject::Line, body)
    }

    /// Start a thread on the file at `path`.
    pub fn add_file_comment(&self, path: &str, body: &str) -> Res<Written> {
        self.start(Self::anchor_on(path, None), Subject::File, body)
    }

    /// Start a thread on the whole workspace (not tied to a file).
    pub fn add_review_comment(&self, body: &str) -> Res<Written> {
        self.start(Self::anchor_on("", None), Subject::Review, body)
    }

    /// Start a thread on the commit `oid` (with its `patch_id` and `subject` for re-anchoring
    /// across history rewrites).
    pub fn add_commit_comment(
        &self,
        oid: &str,
        patch_id: &str,
        subject: &str,
        body: &str,
    ) -> Res<Written> {
        let commit = commit_anchor(oid, patch_id, subject);
        self.start(Self::anchor_on(oid, Some(commit)), Subject::Commit, body)
    }

    /// Start a thread on `(path, side, line)` of the diff of commit `oid`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_commit_line_comment(
        &self,
        repo: &Repository,
        oid: &str,
        patch_id: &str,
        subject: &str,
        path: &str,
        (side, line): (Side, u32),
        body: &str,
    ) -> Res<Written> {
        let lines = commit_file_lines(repo, oid, side, path);
        let mut anchor = build_anchor(&lines, path, side, line, oid.to_owned());
        anchor.commit_anchor = Some(commit_anchor(oid, patch_id, subject));
        self.start(anchor, Subject::Line, body)
    }

    /// Start a thread on the file at `path` in commit `oid`.
    pub fn add_commit_file_comment(
        &self,
        oid: &str,
        patch_id: &str,
        subject: &str,
        path: &str,
        body: &str,
    ) -> Res<Written> {
        let commit = commit_anchor(oid, patch_id, subject);
        self.start(Self::anchor_on(path, Some(commit)), Subject::File, body)
    }

    /// What deleting the comment `comment_id`, in the thread `thread_id`, would delete: a
    /// thread's first comment deletes the thread when it has replies, or is on a commit.
    pub fn deletion(&self, thread_id: &str, comment_id: &str) -> Res<Deletion> {
        let file = self.messages.read()?;
        let thread = file
            .threads
            .iter()
            .find(|t| t.id == thread_id)
            .filter(|t| t.comments.iter().any(|c| c.id == comment_id))
            .ok_or_else(|| {
                Error::Threads("Couldn't delete the comment: it has been deleted".to_owned())
            })?;
        let first = thread.comments[0].id == comment_id;
        Ok(
            if first && (thread.comments.len() > 1 || thread.subject == Subject::Commit) {
                Deletion::Thread {
                    comments: thread.comments.len(),
                }
            } else {
                Deletion::Comment
            },
        )
    }

    /// Delete the thread `thread_id` with all its comments.
    pub fn delete_thread(&self, thread_id: &str) -> Res<()> {
        let mut found = false;
        self.messages.update(|file| {
            if let Some(i) = file.threads.iter().position(|t| t.id == thread_id) {
                file.threads.remove(i);
                found = true;
            }
        })?;
        if !found {
            return Err(Error::Threads(
                "Couldn't delete the thread: it has been deleted".to_owned(),
            ));
        }
        Ok(())
    }

    /// Reattach commit thread `thread_id` to `target_rev` in `repo`, updating its stored OID,
    /// patch-id, and subject.
    pub fn reattach_commit_thread(
        &self,
        thread_id: &str,
        repo: &Repository,
        target_rev: &str,
    ) -> Res<String> {
        let (oid, patch_id, subject) = commit_metadata(repo, target_rev)?;
        let mut found = false;
        self.messages.update(|file| {
            if let Some(thread) = file
                .threads
                .iter_mut()
                .find(|t| t.id == thread_id && t.subject == Subject::Commit)
            {
                found = true;
                thread.anchor.path = oid.clone();
                thread.anchor.commit = oid.clone();
                thread.anchor.commit_anchor = Some(CommitAnchor {
                    oid: oid.clone(),
                    patch_id: patch_id.clone(),
                    subject: subject.clone(),
                });
            }
        })?;
        if !found {
            return Err(Error::Threads(format!(
                "Couldn't reattach: no commit thread {thread_id}"
            )));
        }
        let short = &oid[..oid.len().min(7)];
        Ok(format!("Reattached thread to {short}"))
    }

    /// Match stored `Subject::Commit` threads against `on_screen` (`(full_oid, summary)` pairs,
    /// top-to-bottom).
    ///
    /// Order of matching:
    /// 1. Exact OID match against `on_screen`.
    /// 2. Reachability guard: if the stored OID is still an ancestor of `on_screen[0]`, the commit
    ///    was not rewritten (it is just further down the log), so leave it alone.
    /// 3. Unique `patch_id` match (lazily computed for `on_screen` only when needed): survives
    ///    clean rebase, reorder, cherry-pick, and reword.
    /// 4. Unique `subject` match: survives amend or conflict-resolving rebase (`commit_changed`).
    ///
    /// Whenever a thread uniquely re-anchors (step 3 or 4), its stored anchor is updated on disk
    /// so chained rewrites (e.g. reword then amend) continue to match.
    pub(crate) fn resolve_commit_threads(
        &self,
        repo: &Repository,
        on_screen: &[(String, String)],
    ) -> Res<CommitResolutionCache> {
        let on_screen_oids: Vec<String> = on_screen.iter().map(|(oid, _)| oid.clone()).collect();
        let mut attached: HashMap<String, (String, bool)> = HashMap::new();
        let mut unattached = std::collections::HashSet::new();
        if on_screen.is_empty() {
            return Ok(CommitResolutionCache {
                on_screen_oids,
                attached,
                unattached,
            });
        }

        let file = self.messages.read()?;
        let commit_threads: Vec<&StoredThread> = file
            .threads
            .iter()
            .filter(|t| t.subject == Subject::Commit)
            .collect();
        if commit_threads.is_empty() {
            return Ok(CommitResolutionCache {
                on_screen_oids,
                attached,
                unattached,
            });
        }

        let on_screen_set: std::collections::HashSet<&str> =
            on_screen.iter().map(|(oid, _)| oid.as_str()).collect();
        let top_oid = crate::git::oid(&on_screen[0].0).ok();

        let mut candidates: Vec<&StoredThread> = Vec::new();
        for thread in commit_threads {
            let oid = thread
                .anchor
                .commit_anchor
                .as_ref()
                .map(|a| a.oid.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(thread.anchor.commit.as_str());
            if on_screen_set.contains(oid) {
                attached.insert(thread.id.clone(), (oid.to_owned(), false));
                continue;
            }
            // Reachability guard: if the commit is still an ancestor of the log's top commit, it
            // wasn't rewritten — it's just outside the displayed slice (e.g. `-n`).
            if let (Some(top), Ok(orig)) = (top_oid, crate::git::oid(oid))
                && (top == orig || repo.graph_descendant_of(top, orig).unwrap_or(false))
            {
                continue;
            }
            candidates.push(thread);
        }

        if candidates.is_empty() {
            return Ok(CommitResolutionCache {
                on_screen_oids,
                attached,
                unattached,
            });
        }

        let needs_patch_ids = candidates.iter().any(|t| {
            t.anchor
                .commit_anchor
                .as_ref()
                .is_some_and(|a| !a.patch_id.is_empty())
        });
        let patch_ids: HashMap<String, String> = if needs_patch_ids {
            let oids: Vec<&str> = on_screen.iter().map(|(oid, _)| oid.as_str()).collect();
            commit_patch_ids(repo, &oids)
        } else {
            HashMap::new()
        };

        let mut updates: HashMap<String, CommitAnchor> = HashMap::new();
        for thread in candidates {
            let Some(anchor) = thread.anchor.commit_anchor.as_ref() else {
                unattached.insert(thread.id.clone());
                continue;
            };

            // Step 3: unique patch-id match (break ties by exact subject if unique).
            let patch_match = if !anchor.patch_id.is_empty() {
                let matching: Vec<&(String, String)> = on_screen
                    .iter()
                    .filter(|(oid, _)| {
                        patch_ids.get(oid).map(String::as_str) == Some(anchor.patch_id.as_str())
                    })
                    .collect();
                if matching.len() == 1 {
                    Some(matching[0])
                } else if matching.len() > 1 && !anchor.subject.is_empty() {
                    let by_subj: Vec<&(String, String)> = matching
                        .into_iter()
                        .filter(|(_, subj)| *subj == anchor.subject)
                        .collect();
                    (by_subj.len() == 1).then(|| by_subj[0])
                } else {
                    None
                }
            } else {
                None
            };

            if let Some((new_oid, new_subject)) = patch_match {
                let new_patch_id = patch_ids
                    .get(new_oid)
                    .cloned()
                    .unwrap_or_else(|| anchor.patch_id.clone());
                attached.insert(thread.id.clone(), (new_oid.clone(), false));
                updates.insert(
                    thread.id.clone(),
                    CommitAnchor {
                        oid: new_oid.clone(),
                        patch_id: new_patch_id,
                        subject: new_subject.clone(),
                    },
                );
                continue;
            }

            // Step 4: unique subject match.
            if !anchor.subject.is_empty() {
                let by_subj: Vec<&(String, String)> = on_screen
                    .iter()
                    .filter(|(_, subj)| *subj == anchor.subject)
                    .collect();
                if by_subj.len() == 1 {
                    let (new_oid, new_subject) = by_subj[0];
                    let new_patch_id = patch_ids.get(new_oid).cloned().unwrap_or_else(|| {
                        commit_patch_ids(repo, &[new_oid.as_str()])
                            .remove(new_oid)
                            .unwrap_or_default()
                    });
                    attached.insert(thread.id.clone(), (new_oid.clone(), true));
                    updates.insert(
                        thread.id.clone(),
                        CommitAnchor {
                            oid: new_oid.clone(),
                            patch_id: new_patch_id,
                            subject: new_subject.clone(),
                        },
                    );
                    continue;
                }
            }

            unattached.insert(thread.id.clone());
        }

        if !updates.is_empty() {
            self.messages.update(|file| {
                for thread in &mut file.threads {
                    if let Some(new_anchor) = updates.get(&thread.id) {
                        thread.anchor.path = new_anchor.oid.clone();
                        thread.anchor.commit = new_anchor.oid.clone();
                        thread.anchor.commit_anchor = Some(new_anchor.clone());
                    }
                }
            })?;
        }

        Ok(CommitResolutionCache {
            on_screen_oids,
            attached,
            unattached,
        })
    }

    /// Add a reply to `thread_id`. An agent's reply replaces its unfinished comment in the
    /// thread, if it has one, taking its id.
    pub fn add_reply(&self, thread_id: &str, body: &str) -> Res<Written> {
        let comment = self.new_comment(body, false);
        let mut placed = None;
        self.messages.update(|file| {
            if let Some(thread) = file.threads.iter_mut().find(|t| t.id == thread_id) {
                placed = Some(replace_unfinished(thread, comment));
                if let Some(agent) = &self.agent {
                    super::messages::finish_answered(&mut file.messages, thread_id, agent);
                }
            }
        })?;
        let comment = placed
            .ok_or_else(|| Error::Threads(format!("Couldn't reply: no thread {thread_id}")))?;
        Ok(Written {
            status: ADDED_LOCAL.to_owned(),
            thread: thread_id.to_owned(),
            comment,
        })
    }

    /// Edit `comment_id` in place.
    pub fn edit(&self, comment_id: &str, body: &str) -> Res<()> {
        let mut found = false;
        self.messages.update(|file| {
            for thread in &mut file.threads {
                if let Some(comment) = thread.comments.iter_mut().find(|c| c.id == comment_id) {
                    comment.body = body.to_owned();
                    found = true;
                    break;
                }
            }
        })?;
        if !found {
            return Err(Error::Threads(format!(
                "Couldn't edit: no comment {comment_id}"
            )));
        }
        Ok(())
    }

    /// Delete `comment_id` (and its thread if it was the only comment).
    pub fn delete(&self, comment_id: &str) -> Res<()> {
        let mut found = false;
        let mut has_replies = false;
        self.messages.update(|file| {
            for i in 0..file.threads.len() {
                if let Some(ci) = file.threads[i]
                    .comments
                    .iter()
                    .position(|c| c.id == comment_id)
                {
                    found = true;
                    if ci == 0 && file.threads[i].comments.len() > 1 {
                        has_replies = true;
                    } else if file.threads[i].comments.len() == 1 {
                        file.threads.remove(i);
                    } else {
                        file.threads[i].comments.remove(ci);
                    }
                    break;
                }
            }
        })?;
        if has_replies {
            return Err(Error::Threads(HAS_REPLIES.to_owned()));
        }
        if !found {
            return Err(Error::Threads(format!(
                "Couldn't delete: no comment {comment_id}"
            )));
        }
        Ok(())
    }

    /// Import structured threads from JSON into this workspace. Idempotent by id; a thread
    /// imported for another file moves to that file.
    pub fn import(&self, payload: ImportPayload, default_path: Option<&str>) -> Res<usize> {
        let prepared = prepare_import(payload, default_path, "", |path| self.file_lines(path))?;
        let count = prepared.len();
        self.messages
            .update(|file| merge_imported(&mut file.threads, prepared))?;
        Ok(count)
    }

    /// Send `body` to an agent about `thread`, or the whole workspace, as `@` does, starting
    /// `command` and waiting for it to finish.
    #[cfg(test)]
    pub fn send_message_with_label(
        &self,
        body: &str,
        thread: Option<&str>,
        command: Option<&str>,
        label: Option<&str>,
    ) -> Res<()> {
        use super::messages::{MessageStreamEvent, Route};
        let route = match command {
            Some(command) => Route::Command(command.to_owned()),
            None => Route::Agents(
                self.messages
                    .recipients(body, thread, &Default::default())?,
            ),
        };
        let started = self
            .messages
            .send(body, thread, None, None, route, label, || {
                self.threads_markdown(thread)
            })?;
        for s in started {
            for ev in s.spawned.events {
                if let MessageStreamEvent::Exited {
                    failed: Some(why), ..
                } = ev
                {
                    return Err(Error::Threads(why));
                }
            }
        }
        Ok(())
    }

    /// All threads in this workspace formatted as markdown.
    pub fn markdown(&self) -> Res<String> {
        let title = self
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace");
        Ok(format!(
            "# Threads in {title}\n{}",
            self.threads_markdown(None)?
        ))
    }

    /// The threads, or only the thread `only`, as markdown, each quoting the lines it is on now,
    /// or for a thread on a commit, the lines it was started on.
    pub fn threads_markdown(&self, only: Option<&str>) -> Res<String> {
        let none = || Quote {
            before: vec![],
            text: vec![],
            after: vec![],
        };
        markdown_of(
            &self.messages.read()?.threads,
            &self.threads()?,
            only,
            |thread, anchor| {
                Ok(if thread.commit.is_some() {
                    if thread.subject == Subject::Line {
                        Quote {
                            before: anchor.before.clone(),
                            text: anchor.text.clone(),
                            after: anchor.after.clone(),
                        }
                    } else {
                        none()
                    }
                } else if matches!(thread.subject, Subject::Review | Subject::Commit) {
                    none()
                } else {
                    quote_from_lines(thread, anchor, &self.file_lines(&thread.path)?)
                })
            },
        )
    }

    /// All threads in the format `threads show --json` prints (see [`Shown`]).
    pub fn shown(&self) -> Res<Shown> {
        let working = self.messages.working()?;
        let threads = self
            .threads()?
            .iter()
            .map(|t| ShownThread {
                id: t.id.clone(),
                kind: match t.subject {
                    Subject::Line => "line",
                    Subject::File => "file",
                    Subject::Review => "workspace",
                    Subject::Commit => "commit",
                    Subject::Walkthrough => "walkthrough",
                    Subject::PrBody => "description",
                },
                path: (matches!(t.subject, Subject::Line | Subject::File)).then(|| t.path.clone()),
                line: t.line.map(|(_, n)| n),
                agent: super::agent_work(t, &working).map(|work| match work {
                    super::AgentWork::Waiting { since } => ShownAgent::Waiting { since },
                    super::AgentWork::Working {
                        since,
                        active,
                        progress,
                    } => ShownAgent::Working {
                        since,
                        active,
                        progress,
                    },
                }),
                comments: t
                    .comments
                    .iter()
                    .map(|c| ShownComment {
                        id: c.id.clone(),
                        author: c.author.clone(),
                        agent: c.agent.clone(),
                        body: c.body.clone(),
                        created_at: c.created_at,
                        unfinished: c.unfinished,
                    })
                    .collect(),
            })
            .collect();
        Ok(Shown { threads })
    }

    /// All threads as JSON, for tests.
    #[cfg(test)]
    pub fn json(&self) -> Res<serde_json::Value> {
        let file = self.messages.read()?;
        let threads = self.threads()?;
        type Place = (Option<(Side, u32)>, Option<u32>);
        let places: HashMap<String, Place> = threads
            .iter()
            .map(|t| (t.id.clone(), (t.line, t.start_line)))
            .collect();
        let threads: Vec<serde_json::Value> = file
            .threads
            .iter()
            .map(|t| {
                let (line, start_line) = places.get(&t.id).copied().unwrap_or_default();
                serde_json::json!({
                    "id": t.id,
                    "path": t.anchor.path,
                    "subject": t.subject,
                    "commit": (!t.anchor.commit.is_empty()).then_some(&t.anchor.commit),
                    "commit_subject": t.anchor.commit_anchor.as_ref().map(|a| &a.subject),
                    "side": t.anchor.side,
                    "line": line.map(|(_, n)| n),
                    "start_line": start_line,
                    "resolved": t.resolved,
                    "comments": t.comments.iter().map(|c| serde_json::json!({
                        "id": c.id,
                        "local_only": true,
                        "unfinished": c.unfinished,
                        "author": c.author,
                        "agent": c.agent,
                        "session": c.session,
                        "body": c.body,
                        "created_at": c.created_at,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        Ok(serde_json::json!({
            "root": self.root.to_string_lossy(),
            "threads": threads,
        }))
    }
}

/// Workspace threads as `threads show --json` prints them: the one JSON form of delta's threads
/// that programs may read. These types are its format; change them only on purpose. It may change
/// between versions.
#[derive(serde::Serialize)]
pub(crate) struct Shown {
    pub threads: Vec<ShownThread>,
}

#[derive(serde::Serialize)]
pub(crate) struct ShownThread {
    pub id: String,
    /// What the thread is on: a `line` or a whole `file`, the whole `workspace`, or a `commit`.
    pub kind: &'static str,
    /// The file, for a thread on a line or a file.
    pub path: Option<String>,
    /// The line the thread is on now, or none if it has gone, or the thread is not on a line.
    pub line: Option<u32>,
    /// What an agent is doing about the thread, if anything (see [`super::agent_work`]).
    pub agent: Option<ShownAgent>,
    pub comments: Vec<ShownComment>,
}

#[derive(serde::Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub(crate) enum ShownAgent {
    /// A message about the thread, sent at `since`, waits for an agent to be given it.
    Waiting {
        since: chrono::DateTime<chrono::FixedOffset>,
    },
    /// An agent was given a message about the thread at `since`, and last showed that it is working
    /// at `active`, when it wrote `progress` if it has.
    Working {
        since: chrono::DateTime<chrono::FixedOffset>,
        active: chrono::DateTime<chrono::FixedOffset>,
        progress: Option<String>,
    },
}

#[derive(serde::Serialize)]
pub(crate) struct ShownComment {
    pub id: String,
    pub author: String,
    /// The agent that wrote the comment, or none for the person.
    pub agent: Option<String>,
    pub body: String,
    pub created_at: chrono::DateTime<chrono::FixedOffset>,
    /// Whether it is an agent's progress, which its reply replaces.
    pub unfinished: bool,
}

impl WorkspaceThreads {
    /// The threads, placed in the files as they are now.
    pub fn threads(&self) -> Res<Vec<Thread>> {
        let file = self.messages.read()?;
        let mut files: HashMap<String, Vec<String>> = HashMap::new();
        let mut threads = Vec::with_capacity(file.threads.len());
        for thread in file.threads {
            let anchor = &thread.anchor;
            let (line, anchor_changed, start_line, commit) = if !anchor.commit.is_empty() {
                let line = (thread.subject == Subject::Line).then_some((anchor.side, anchor.line));
                (line, false, anchor.start_line, Some(anchor.commit.clone()))
            } else {
                let located = if matches!(
                    thread.subject,
                    Subject::File
                        | Subject::Review
                        | Subject::Walkthrough
                        | Subject::PrBody
                        | Subject::Commit
                ) || anchor.text.is_empty()
                {
                    None
                } else {
                    if !files.contains_key(&anchor.path) {
                        files.insert(anchor.path.clone(), self.file_lines(&anchor.path)?);
                    }
                    locate(anchor, &files[&anchor.path])
                };
                let line = located.map(|l| (Side::New, l.line));
                let anchor_changed = located.is_some_and(|l| !l.exact);
                let start_line = line.and_then(|(_, line)| anchor.start_line_at(line));
                (line, anchor_changed, start_line, None)
            };
            let comments = thread
                .comments
                .into_iter()
                .map(|c| Comment {
                    id: c.id,
                    author: c.author,
                    agent: c.agent.clone(),
                    session: c.session,
                    body: c.body,
                    url: None,
                    created_at: c.created_at,
                    draft: false,
                    local_only: true,
                    unfinished: c.unfinished,
                    reactions: vec![],
                    pending: false,
                    submitted: false,
                    editable: c.agent.is_none(),
                })
                .collect();
            let commit_subject = thread
                .anchor
                .commit_anchor
                .as_ref()
                .map(|a| a.subject.clone());
            threads.push(Thread {
                id: thread.id,
                path: thread.anchor.path,
                line,
                anchor_changed,
                start_line,
                subject: thread.subject,
                resolved: thread.resolved,
                deleted_on_github: false,
                commit,
                commit_subject,
                comments,
            });
        }
        Ok(threads)
    }
}

/// What a thread on a commit records of it, to follow it across history rewrites.
fn commit_anchor(oid: &str, patch_id: &str, subject: &str) -> CommitAnchor {
    CommitAnchor {
        oid: oid.to_owned(),
        patch_id: patch_id.to_owned(),
        subject: subject.to_owned(),
    }
}

/// Compute stable git patch-ids for `oids` in one `git log | git patch-id --stable` pipeline.
/// Commits with empty diffs (or merge commits) are omitted from the returned map.
pub(crate) fn commit_patch_ids(repo: &Repository, oids: &[&str]) -> HashMap<String, String> {
    if oids.is_empty() {
        return HashMap::new();
    }
    let dir = repo.workdir().unwrap_or_else(|| repo.path());
    let mut log_cmd = std::process::Command::new("git");
    log_cmd
        .current_dir(dir)
        .args([
            "log",
            "--no-walk=unsorted",
            "--no-ext-diff",
            "--no-textconv",
            "--format=commit %H",
            "-p",
        ])
        .args(oids)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let Ok(mut log_child) = log_cmd.spawn() else {
        return HashMap::new();
    };
    let Some(log_stdout) = log_child.stdout.take() else {
        let _ = log_child.wait();
        return HashMap::new();
    };
    let patch_id_out = std::process::Command::new("git")
        .current_dir(dir)
        .args(["patch-id", "--stable"])
        .stdin(log_stdout)
        .stderr(std::process::Stdio::null())
        .output();
    let _ = log_child.wait();
    let Ok(output) = patch_id_out else {
        return HashMap::new();
    };
    if !output.status.success() {
        return HashMap::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut map = HashMap::new();
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(patch_id), Some(oid)) = (parts.next(), parts.next()) {
            map.insert(oid.to_owned(), patch_id.to_owned());
        }
    }
    map
}

/// Resolve `rev` in `repo` to `(full_oid, patch_id, subject)`.
pub(crate) fn commit_metadata(repo: &Repository, rev: &str) -> Res<(String, String, String)> {
    let commit = repo
        .revparse_single(rev)
        .and_then(|obj| obj.peel_to_commit())
        .map_err(|e| Error::Threads(format!("Couldn't find commit {rev}: {e}")))?;
    let oid = commit.id().to_string();
    let subject = commit.summary().ok().flatten().unwrap_or("").to_owned();
    let patch_id = commit_patch_ids(repo, &[oid.as_str()])
        .remove(&oid)
        .unwrap_or_default();
    Ok((oid, patch_id, subject))
}

/// Lines of `path` in `oid`'s tree (`Side::New`), or in its first parent's tree under the name
/// the file had there (`Side::Old`).
fn commit_file_lines(repo: &Repository, oid: &str, side: Side, path: &str) -> Vec<String> {
    let Ok(oid) = crate::git::oid(oid) else {
        return vec![];
    };
    let Ok(commit) = repo.find_commit(oid) else {
        return vec![];
    };
    let Ok(new) = commit.tree() else {
        return vec![];
    };
    let (tree, path) = match side {
        Side::New => (new, path.to_owned()),
        Side::Old => {
            let Ok(old) = commit.parent(0).and_then(|parent| parent.tree()) else {
                return vec![];
            };
            let Ok(old_path) = crate::git::old_path(repo, &old, &new, path) else {
                return vec![];
            };
            (old, old_path)
        }
    };
    let Ok(entry) = tree.get_path(Path::new(&path)) else {
        return vec![];
    };
    let Ok(blob) = repo.find_blob(entry.id()) else {
        return vec![];
    };
    String::from_utf8_lossy(blob.content())
        .lines()
        .map(str::to_owned)
        .collect()
}
