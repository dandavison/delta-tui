use crate::{Res, error::Error, threads::db::Changes};
use git2::Repository;
use notify::{
    ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher, WatcherKind,
    event::ModifyKind,
};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

pub struct FileWatcher {
    pending_updates: Arc<AtomicBool>,
    pending_thread_updates: Arc<AtomicBool>,
    /// The database of the threads shown, which is asked whether another connection has
    /// committed to it each time [`FileWatcher::pending_thread_updates`] is called. File events
    /// can't say: a commit writes to the `-wal` file before it can be seen, and nothing after.
    database: Changes,
    /// Whether the watcher has started watching, which it does on a thread of its own some time
    /// after [`FileWatcher::new`] returns: on macOS, registering with fseventsd has taken over
    /// half a second. A change made before then is not seen. Only tests read it, to wait for it.
    #[cfg_attr(not(test), allow(dead_code))]
    watching: Arc<AtomicBool>,
    /// The paths whose changes it has taken as reasons to refresh, kept only in tests, which read
    /// it to say what the watcher saw.
    #[cfg_attr(not(test), allow(dead_code))]
    seen: Arc<Mutex<Vec<PathBuf>>>,
    /// What went wrong in the watcher's thread, for the user to be told: until they are, the
    /// screens may not show changes made elsewhere.
    errors: Arc<Mutex<Vec<String>>>,
}

impl FileWatcher {
    pub fn new(repo: &Repository) -> Res<Self> {
        let pending_updates = Arc::new(AtomicBool::new(false));
        let pending_updates_w = pending_updates.clone();
        let pending_thread_updates = Arc::new(AtomicBool::new(false));
        let pending_thread_updates_w = pending_thread_updates.clone();
        let errors = Arc::new(Mutex::new(vec![]));
        let errors_w = Arc::clone(&errors);
        let watching = Arc::new(AtomicBool::new(false));
        let watching_w = Arc::clone(&watching);
        let seen = Arc::new(Mutex::new(vec![]));
        let seen_w = Arc::clone(&seen);
        let git_dir = repo.path().to_path_buf();
        let workdir = repo.workdir().expect("Bare repos unhandled").to_path_buf();
        // The repository's database, which has its reviews and its worktrees' threads.
        let database =
            Changes::without_waiting(crate::threads::db::repository_path(repo.commondir()))?;

        std::thread::spawn(move || {
            match watch(
                &git_dir,
                &workdir,
                pending_updates_w,
                pending_thread_updates_w,
                Arc::clone(&errors_w),
                seen_w,
            ) {
                Ok(()) => watching_w.store(true, Ordering::Relaxed),
                Err(e) => report(&errors_w, format!("File watcher stopped: {e}")),
            }
        });

        Ok(Self {
            pending_updates,
            pending_thread_updates,
            database,
            watching,
            seen,
            errors,
        })
    }

    /// Watch a single file, and the database holding its workspace threads, when running outside
    /// a git repo.
    pub fn for_file(file: &Path, store: &Path) -> Res<Self> {
        let pending_updates = Arc::new(AtomicBool::new(false));
        let pending_updates_w = pending_updates.clone();
        let errors = Arc::new(Mutex::new(vec![]));
        let errors_w = Arc::clone(&errors);
        let watching = Arc::new(AtomicBool::new(false));
        let watching_w = Arc::clone(&watching);
        let seen = Arc::new(Mutex::new(vec![]));
        let seen_w = Arc::clone(&seen);
        let file = file.to_path_buf();
        let database = Changes::without_waiting(store.to_path_buf())?;

        std::thread::spawn(move || {
            match watch_file(&file, pending_updates_w, Arc::clone(&errors_w), seen_w) {
                Ok(()) => watching_w.store(true, Ordering::Relaxed),
                Err(e) => report(&errors_w, format!("File watcher stopped: {e}")),
            }
        });

        Ok(Self {
            pending_updates,
            pending_thread_updates: Arc::new(AtomicBool::new(false)),
            database,
            watching,
            seen,
            errors,
        })
    }

    pub fn pending_updates(&self) -> bool {
        self.pending_updates.swap(false, Ordering::Relaxed)
    }

    /// Whether only threads changed: another connection committed to their database, or an agent
    /// began or stopped listening. They need redrawing, not a full repo refresh.
    pub fn pending_thread_updates(&mut self) -> bool {
        let committed = match self.database.changed() {
            Ok(changed) => changed,
            Err(e) => {
                report(
                    &self.errors,
                    format!("Couldn't look for changes to threads: {e}"),
                );
                false
            }
        };
        if committed {
            log::info!("Threads changed: {:?}", self.database.path());
            saw(&self.seen, self.database.path().to_owned());
        }
        self.pending_thread_updates.swap(false, Ordering::Relaxed) || committed
    }

    /// Whether the watcher has started watching.
    #[cfg(test)]
    pub fn is_watching(&self) -> bool {
        self.watching.load(Ordering::Relaxed)
    }

    /// The paths whose changes it has taken as reasons to refresh since last asked.
    #[cfg(test)]
    pub fn take_seen(&self) -> Vec<PathBuf> {
        std::mem::take(
            &mut *self
                .seen
                .lock()
                .expect("no watcher thread panics holding it"),
        )
    }

    /// What has gone wrong since last asked.
    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .errors
                .lock()
                .expect("no watcher thread panics holding it"),
        )
    }
}

/// Keep `path` in `seen`, in tests only: otherwise `seen` would grow with each change.
fn saw(seen: &Mutex<Vec<PathBuf>>, path: PathBuf) {
    if cfg!(test) {
        seen.lock()
            .expect("no watcher thread panics holding it")
            .push(path);
    }
}

fn report(errors: &Mutex<Vec<String>>, error: String) {
    log::error!("{error}");
    errors
        .lock()
        .expect("no watcher thread panics holding it")
        .push(error);
}

fn watch(
    git_dir: &Path,
    workdir: &Path,
    pending_updates_w: Arc<AtomicBool>,
    pending_thread_updates_w: Arc<AtomicBool>,
    errors: Arc<Mutex<Vec<String>>>,
    seen: Arc<Mutex<Vec<PathBuf>>>,
) -> Res<()> {
    let repo = open(git_dir, workdir).map_err(Error::OpenRepo)?;
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let workdir = canonical(workdir);
    let git_dirs = GitDirs {
        git_dir: canonical(repo.path()),
        common_dir: canonical(repo.commondir()),
    };
    // A linked worktree's git dir and refs live outside its working directory.
    let common_dir_outside_workdir =
        (!git_dirs.common_dir.starts_with(&workdir)).then(|| git_dirs.common_dir.clone());

    // inotify watches each directory by itself, so those whose changes can't matter need not be
    // watched. The others watch a whole tree at once.
    let watches_each_directory = RecommendedWatcher::kind() == WatcherKind::Inotify;
    let mut roots = vec![workdir.clone()];
    roots.extend(common_dir_outside_workdir);
    let tree = Tree {
        workdir: workdir.clone(),
        git_dirs: git_dirs.clone(),
    };
    let (unwatched, to_watch) = mpsc::channel();
    let pending_updates = Arc::clone(&pending_updates_w);
    let pending_thread_updates = Arc::clone(&pending_thread_updates_w);
    let errors_w = Arc::clone(&errors);

    let handler = move |res: Result<Event, notify::Error>| {
        let event = match res {
            Ok(event) => event,
            Err(e) => {
                report(&errors, format!("File watcher error: {e}"));
                return;
            }
        };
        if !is_changed(&event) {
            return;
        }

        for path in event.paths {
            if watches_each_directory {
                if is_new_directory(&event.kind, &path) {
                    let _ = unwatched.send(path.clone());
                } else if git_dirs.says_what_is_ignored(&path) {
                    let _ = unwatched.send(workdir.clone());
                }
            }
            // A directory is modified, as Windows says, when what is in it changes, as when a lock
            // file comes and goes; what changed is reported with its own path.
            if matches!(event.kind, EventKind::Modify(_)) && path.is_dir() {
                continue;
            }
            if git_dirs.is_listener(&path) {
                log::info!("Listening agents changed: {:?} ({:?})", path, event.kind);
                saw(&seen, path);
                pending_thread_updates_w.store(true, Ordering::Relaxed);
                break;
            }
            // Commits to the database are looked for by `pending_thread_updates`.
            if git_dirs.is_delta(&path) {
                continue;
            }
            let relevant = match git_dirs.is_relevant(&path) {
                Some(relevant) => relevant,
                None => match repo.status_should_ignore(&path) {
                    Ok(ignored) => !ignored,
                    Err(e) => {
                        report(
                            &errors,
                            format!(
                                "File watcher couldn't tell whether git ignores {}: {e}",
                                path.display()
                            ),
                        );
                        true
                    }
                },
            };
            if relevant {
                log::info!("File changed: {:?} ({:?})", path, event.kind);
                saw(&seen, path);
                pending_updates_w.store(true, Ordering::Relaxed);
                break;
            }
        }
    };
    // Symlinks are not followed, as git doesn't look through a symlink to a directory. Where
    // directories link to each other, as a pnpm workspace's packages do, there are exponentially
    // many paths through the links, and inotify's watcher would walk and keep every one of them.
    let mut watcher = RecommendedWatcher::new(
        handler,
        notify::Config::default().with_follow_symlinks(false),
    )
    .map_err(Error::FileWatcher)?;

    if watches_each_directory {
        // Passed over among the other worktrees'.
        if tree.git_dirs.git_dir != tree.git_dirs.common_dir {
            roots.push(tree.git_dirs.git_dir.clone());
        }
        let mut watch = move |dir: &Path| watcher.watch(dir, RecursiveMode::NonRecursive);
        tree.watch(roots, &mut watch)?;

        // On a thread of its own, as the watcher waits for the thread its handler is called on.
        std::thread::spawn(move || {
            while let Ok(dir) = to_watch.recv() {
                let (threads, others) = std::iter::once(dir)
                    .chain(to_watch.try_iter())
                    .partition(|dir| tree.git_dirs.is_delta(dir));
                for (dirs, pending) in [
                    (threads, &pending_thread_updates),
                    (others, &pending_updates),
                ] {
                    match tree.watch(dirs, &mut watch) {
                        // What was put in them before they were watched has not been seen.
                        Ok(true) => pending.store(true, Ordering::Relaxed),
                        Ok(false) => {}
                        Err(e) => report(&errors_w, e.to_string()),
                    }
                }
            }
        });
    } else {
        // Adding both paths before committing starts one FSEvents stream. Calling
        // `watch` for each would start a stream and then restart it, and each
        // start registers the stream with fseventsd, which has taken over 100ms.
        let mut paths = watcher.paths_mut();
        for root in &roots {
            paths
                .add(root, RecursiveMode::Recursive)
                .map_err(Error::FileWatcher)?;
        }
        paths.commit().map_err(Error::FileWatcher)?;
        std::mem::forget(watcher);
    }

    log::info!(
        "File watcher started (kind: {:?})",
        RecommendedWatcher::kind()
    );
    Ok(())
}

fn open(git_dir: &Path, workdir: &Path) -> Result<Repository, git2::Error> {
    let mut repo = Repository::open(git_dir)?;
    repo.set_workdir(workdir, false)?;
    Ok(repo)
}

/// Whether `event`, of `path`, is of a directory made or moved there. A symlink to one is not.
fn is_new_directory(event: &EventKind, path: &Path) -> bool {
    matches!(
        event,
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
    ) && path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
}

/// A repository's directories, for a watcher that watches each by itself.
pub(crate) struct Tree {
    pub workdir: PathBuf,
    pub git_dirs: GitDirs,
}

impl Tree {
    /// Calls `watch` with each of `dirs` and the directories under them whose changes can matter,
    /// and returns whether there were any.
    pub fn watch(
        &self,
        mut dirs: Vec<PathBuf>,
        watch: &mut impl FnMut(&Path) -> notify::Result<()>,
    ) -> Res<bool> {
        // Opened each time, as it keeps what it reads of each directory it is asked about.
        let repo = open(&self.git_dirs.git_dir, &self.workdir).map_err(Error::OpenRepo)?;
        dirs.sort();
        dirs.dedup();
        dirs.retain(|dir| self.can_matter(&repo, dir));
        let any = !dirs.is_empty();
        while let Some(dir) = dirs.pop() {
            // Watched before it is read, so that no directory made meanwhile is missed.
            match watch(&dir) {
                Ok(()) => {}
                Err(e) if matches!(e.kind, ErrorKind::MaxFilesWatch) => {
                    return Err(Error::FileWatcher(e));
                }
                // It is gone, or can't be read.
                Err(e) => {
                    log::info!("Not watching {dir:?}: {e}");
                    continue;
                }
            }
            dirs.extend(
                fs::read_dir(&dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .map(|entry| entry.path())
                    .filter(|dir| self.can_matter(&repo, dir)),
            );
        }
        Ok(any)
    }

    /// Whether changes in the directory `dir` can matter: not if git ignores it, unless git tracks
    /// a file in it, as with `.vscode/` and `!.vscode/settings.json` in .gitignore.
    fn can_matter(&self, repo: &Repository, dir: &Path) -> bool {
        self.git_dirs.is_relevant(dir).unwrap_or_else(|| {
            !repo.status_should_ignore(dir).unwrap_or(false)
                || dir.strip_prefix(&self.workdir).is_ok_and(|rel| {
                    repo.index()
                        .is_ok_and(|index| index.find_prefix(index_prefix(rel)).is_ok())
                })
        })
    }
}

/// What the paths of files in the directory `rel` start with in git's index, which has `/` between
/// names on Windows too.
fn index_prefix(rel: &Path) -> OsString {
    let mut prefix = OsString::new();
    for name in rel {
        prefix.push(name);
        prefix.push("/");
    }
    prefix
}

fn watch_file(
    file: &Path,
    pending_updates_w: Arc<AtomicBool>,
    errors: Arc<Mutex<Vec<String>>>,
    seen: Arc<Mutex<Vec<PathBuf>>>,
) -> Res<()> {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let file_dir = file.parent().map(canonical);
    let file_target = file_dir
        .as_ref()
        .and_then(|d| file.file_name().map(|n| d.join(n)));

    let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        let event = match res {
            Ok(event) => event,
            Err(e) => {
                report(&errors, format!("File watcher error: {e}"));
                return;
            }
        };
        if !is_changed(&event) {
            return;
        }
        for path in event.paths {
            if matches!(event.kind, EventKind::Modify(_)) && path.is_dir() {
                continue;
            }
            if file_target.as_deref() == Some(path.as_path()) {
                saw(&seen, path);
                pending_updates_w.store(true, Ordering::Relaxed);
                break;
            }
        }
    })
    .map_err(Error::FileWatcher)?;

    if let Some(dir) = &file_dir {
        watcher
            .watch(dir, RecursiveMode::NonRecursive)
            .map_err(Error::FileWatcher)?;
    }
    std::mem::forget(watcher);
    Ok(())
}

/// For a linked worktree, `git_dir` is `<common_dir>/worktrees/<name>`.
/// Otherwise the two are the same directory.
#[derive(Clone)]
pub(crate) struct GitDirs {
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
}

impl GitDirs {
    /// Whether `path` is a file that says what git ignores in the repository.
    fn says_what_is_ignored(&self, path: &Path) -> bool {
        path.file_name().is_some_and(|name| name == ".gitignore")
            || path == self.common_dir.join("info/exclude")
    }

    /// Whether `path` is under `<common_dir>/delta/`, where delta keeps the repository's
    /// database and its record of listening agents.
    fn is_delta(&self, path: &Path) -> bool {
        path.strip_prefix(&self.common_dir)
            .is_ok_and(|rel| rel.starts_with("delta"))
    }

    /// Whether `path` is the record of a listening agent (not a lock file).
    fn is_listener(&self, path: &Path) -> bool {
        path.strip_prefix(&self.common_dir)
            .is_ok_and(|rel| rel.starts_with("delta/review/listeners"))
            && path.extension().is_none_or(|ext| ext != "lock")
    }

    /// Whether a change to `path` can affect what gitu shows, or `None` if
    /// `path` is not in the repository's git directories.
    fn is_relevant(&self, path: &Path) -> Option<bool> {
        let rel = path.strip_prefix(&self.common_dir).ok()?;

        // Lock files are transient; the write they guard shows up as a change
        // to the locked file itself.
        if path.extension().is_some_and(|ext| ext == "lock") {
            return Some(false);
        }

        if self.git_dir != self.common_dir && path.starts_with(&self.git_dir) {
            return Some(true);
        }

        // New objects are always followed by a change to a ref or the index.
        // Other worktrees' HEAD and index do not affect this one.
        Some(!(rel.starts_with("objects") || rel.starts_with("worktrees")))
    }
}

fn is_changed(event: &Event) -> bool {
    matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    )
}
