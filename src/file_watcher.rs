use crate::{Res, error::Error, threads::db::Changes};
use git2::{Index, Repository};
use notify::{
    Config, ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher, WatcherKind,
    event::ModifyKind,
};
use std::{
    cell::OnceCell,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
};

/// How many events can wait for the watcher's thread. Any more are dropped, and everything is
/// looked at again instead.
const MAX_QUEUED_EVENTS: usize = 4096;

/// Watches for changes on a thread of its own until it is dropped.
pub struct FileWatcher {
    found: Arc<Found>,
    events: EventSender,
    /// The database of the threads shown, which is asked whether another connection has
    /// committed to it each time [`FileWatcher::pending_thread_updates`] is called. File events
    /// can't say: a commit writes to the `-wal` file before it can be seen, and nothing after.
    database: Changes,
}

/// What the watcher's thread has found, for the TUI's to take.
#[derive(Default)]
struct Found {
    pending_updates: AtomicBool,
    pending_thread_updates: AtomicBool,
    /// Whether the watcher has started watching, which it does on a thread of its own some time
    /// after [`FileWatcher::new`] returns: on macOS, registering with fseventsd has taken over
    /// half a second. A change made before then is not seen. Only tests read it, to wait for it.
    watching: AtomicBool,
    /// The paths whose changes it has taken as reasons to refresh, for tests to say what the
    /// watcher saw. Nothing else would empty it, so it is kept only in tests.
    #[cfg(test)]
    seen: Mutex<Vec<PathBuf>>,
    /// What went wrong in the watcher's thread, for the user to be told: until they are, the
    /// screens may not show changes made elsewhere.
    errors: Mutex<Vec<String>>,
}

impl Found {
    fn saw(&self, _path: &Path) {
        #[cfg(test)]
        self.seen
            .lock()
            .expect("no watcher thread panics holding it")
            .push(_path.to_owned());
    }

    fn report(&self, error: String) {
        log::error!("{error}");
        self.errors
            .lock()
            .expect("no watcher thread panics holding it")
            .push(error);
    }
}

impl FileWatcher {
    pub fn new(repo: &Repository) -> Res<Self> {
        let git_dir = repo.path().to_path_buf();
        let workdir = repo.workdir().expect("Bare repos unhandled").to_path_buf();
        // The repository's database, which has its reviews and its worktrees' threads.
        let database =
            Changes::without_waiting(crate::threads::db::repository_path(repo.commondir()))?;

        Ok(Self::start(database, move |found, sender, events| {
            watch(&git_dir, &workdir, found, sender, events)
        }))
    }

    /// Watch a single file, and the database holding its workspace threads, when running outside
    /// a git repo.
    pub fn for_file(file: &Path, store: &Path) -> Res<Self> {
        let file = file.to_path_buf();
        let database = Changes::without_waiting(store.to_path_buf())?;

        Ok(Self::start(database, move |found, sender, events| {
            watch_file(&file, found, sender, events)
        }))
    }

    /// Runs `watch` on a thread of its own. It is to return once there are no more `Events`.
    fn start(
        database: Changes,
        watch: impl FnOnce(&Found, EventSender, &Events) -> Res<()> + Send + 'static,
    ) -> Self {
        let found = Arc::new(Found::default());
        let (sender, events) = event_queue();
        let watcher = Self {
            found: Arc::clone(&found),
            events: sender.clone(),
            database,
        };
        std::thread::spawn(move || {
            if let Err(e) = watch(&found, sender, &events) {
                found.report(format!("File watcher stopped: {e}"));
            }
        });
        watcher
    }

    pub fn pending_updates(&self) -> bool {
        self.found.pending_updates.swap(false, Ordering::Relaxed)
    }

    /// Whether only threads changed: another connection committed to their database, or an agent
    /// began or stopped listening. They need redrawing, not a full repo refresh.
    pub fn pending_thread_updates(&mut self) -> bool {
        let committed = match self.database.changed() {
            Ok(changed) => changed,
            Err(e) => {
                self.found
                    .report(format!("Couldn't look for changes to threads: {e}"));
                false
            }
        };
        if committed {
            log::info!("Threads changed: {:?}", self.database.path());
            self.found.saw(self.database.path());
        }
        self.found
            .pending_thread_updates
            .swap(false, Ordering::Relaxed)
            || committed
    }

    /// Whether the watcher has started watching.
    #[cfg(test)]
    pub fn is_watching(&self) -> bool {
        self.found.watching.load(Ordering::Relaxed)
    }

    /// The paths whose changes it has taken as reasons to refresh since last asked.
    #[cfg(test)]
    pub fn take_seen(&self) -> Vec<PathBuf> {
        std::mem::take(
            &mut *self
                .found
                .seen
                .lock()
                .expect("no watcher thread panics holding it"),
        )
    }

    /// What has gone wrong since last asked.
    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .found
                .errors
                .lock()
                .expect("no watcher thread panics holding it"),
        )
    }
}

impl Drop for FileWatcher {
    fn drop(&mut self) {
        self.events.stop();
    }
}

fn event_queue() -> (EventSender, Events) {
    let (queue, queued) = sync_channel(MAX_QUEUED_EVENTS);
    let missed = Arc::new(AtomicBool::new(false));
    let stopped = Arc::new(AtomicBool::new(false));
    let events = Events {
        queued,
        missed: Arc::clone(&missed),
        stopped: Arc::clone(&stopped),
    };
    let sender = EventSender {
        queue,
        missed,
        stopped,
    };
    (sender, events)
}

/// Sends events from notify's thread to the watcher's. It never waits: the watcher's thread waits
/// for notify's when it adds a directory, so the two would wait for each other.
#[derive(Clone)]
struct EventSender {
    /// `None` only wakes the watcher's thread, to look at the flags.
    queue: SyncSender<Option<notify::Result<Event>>>,
    /// Whether an event was dropped since the queue was full.
    missed: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}

impl EventSender {
    fn send(&self, event: notify::Result<Event>) {
        // Every file opened and closed is an event too.
        if event
            .as_ref()
            .is_ok_and(|event| !is_changed(event) && !event.need_rescan())
        {
            return;
        }
        if let Err(TrySendError::Full(_)) = self.queue.try_send(Some(event)) {
            self.missed.store(true, Ordering::SeqCst);
            self.wake();
        }
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.wake();
    }

    /// If the queue is full, the watcher's thread has yet to take from it, and looks at the flags
    /// when it does.
    fn wake(&self) {
        let _ = self.queue.try_send(None);
    }
}

struct Events {
    queued: Receiver<Option<notify::Result<Event>>>,
    missed: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}

struct Batch {
    events: Vec<notify::Result<Event>>,
    /// Whether there were changes that are not among `events`.
    missed: bool,
}

impl Events {
    /// Waits for events, and takes those that have queued. `None` once the [`FileWatcher`] is
    /// dropped.
    fn next(&self) -> Option<Batch> {
        let first = self.queued.recv().ok()?;
        let mut events: Vec<_> = std::iter::once(first)
            .chain(self.queued.try_iter().take(MAX_QUEUED_EVENTS))
            .flatten()
            .collect();
        if self.stopped.load(Ordering::SeqCst) {
            return None;
        }
        let queued = events.len();
        events.retain(|event| !event.as_ref().is_ok_and(Event::need_rescan));
        let missed = self.missed.swap(false, Ordering::SeqCst) || events.len() < queued;
        Some(Batch { events, missed })
    }
}

fn new_watcher(sender: EventSender) -> Res<RecommendedWatcher> {
    RecommendedWatcher::new(
        move |event| sender.send(event),
        // Git doesn't look through a symlink to a directory. Where packages link to each other, as
        // pnpm's workspaces do, there are exponentially many paths through the links, and notify
        // follows and keeps every one.
        Config::default().with_follow_symlinks(false),
    )
    .map_err(Error::FileWatcher)
}

fn watch(
    git_dir: &Path,
    workdir: &Path,
    found: &Found,
    sender: EventSender,
    events: &Events,
) -> Res<()> {
    let mut watched = Watched::new(git_dir, workdir, new_watcher(sender)?)?;
    watched.add_all().map_err(Error::FileWatcher)?;

    log::info!(
        "File watcher started (kind: {:?})",
        RecommendedWatcher::kind()
    );
    found.watching.store(true, Ordering::Relaxed);

    while let Some(batch) = events.next() {
        watched.handle(batch, found);
    }
    Ok(())
}

/// The directories watched for a repository.
struct Watched {
    watcher: RecommendedWatcher,
    /// The repository's working directory, without symlinks.
    workdir: PathBuf,
    git_dirs: GitDirs,
    /// Says what git ignores. It keeps what it read of each directory it was asked about, even
    /// once the directory is gone, so it is opened again when there are new directories.
    repo: Repository,
}

impl Watched {
    fn new(git_dir: &Path, workdir: &Path, watcher: RecommendedWatcher) -> Res<Self> {
        let repo = open(git_dir, workdir).map_err(Error::OpenRepo)?;
        let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        Ok(Self {
            watcher,
            workdir: canonical(workdir),
            git_dirs: GitDirs {
                git_dir: canonical(repo.path()),
                common_dir: canonical(repo.commondir()),
            },
            repo,
        })
    }

    /// Watch everything whose changes can matter. What is watched already stays so.
    fn add_all(&mut self) -> notify::Result<()> {
        // A linked worktree's git dir and refs live outside its working directory.
        let common_dir_outside_workdir = (!self.git_dirs.common_dir.starts_with(&self.workdir))
            .then(|| self.git_dirs.common_dir.clone());

        if adds_each_directory() {
            let mut roots = vec![self.workdir.clone()];
            roots.extend(common_dir_outside_workdir);
            // It is among the other worktrees', which are passed over.
            if self.git_dirs.git_dir != self.git_dirs.common_dir {
                roots.push(self.git_dirs.git_dir.clone());
            }
            return self.add_trees(roots);
        }

        // Adding both paths before committing starts one FSEvents stream. Calling
        // `watch` for each would start a stream and then restart it, and each
        // start registers the stream with fseventsd, which has taken over 100ms.
        let mut paths = self.watcher.paths_mut();
        paths.add(&self.workdir, RecursiveMode::Recursive)?;
        if let Some(common_dir) = common_dir_outside_workdir {
            paths.add(&common_dir, RecursiveMode::Recursive)?;
        }
        paths.commit()
    }

    /// Watch `dirs` and the directories under them, except those whose changes can't matter.
    fn add_trees(&mut self, mut dirs: Vec<PathBuf>) -> notify::Result<()> {
        let index = OnceCell::new();
        while let Some(dir) = dirs.pop() {
            // Watched before it is read, so that no directory made meanwhile is missed.
            match self.watcher.watch(&dir, RecursiveMode::NonRecursive) {
                Ok(()) => {}
                Err(e) if matches!(e.kind, ErrorKind::MaxFilesWatch) => return Err(e),
                // It is gone, or git can't read it either.
                Err(e) => {
                    log::info!("Not watching {dir:?}: {e}");
                    continue;
                }
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            dirs.extend(
                entries
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .map(|entry| entry.path())
                    .filter(|dir| self.can_matter(dir, &index)),
            );
        }
        Ok(())
    }

    /// Whether changes in the directory `dir` can matter. `index` is read if it is needed.
    fn can_matter(&self, dir: &Path, index: &OnceCell<Option<Index>>) -> bool {
        if self.git_dirs.is_delta(dir) {
            return true;
        }
        if let Some(relevant) = self.git_dirs.is_relevant(dir) {
            return relevant;
        }
        if !self.repo.status_should_ignore(dir).unwrap_or(false) {
            return true;
        }
        // Git shows changes to a file it tracks in a directory it ignores, as with `.vscode/` and
        // `!.vscode/*.json` in .gitignore.
        let index = index.get_or_init(|| Index::open(&self.git_dirs.git_dir.join("index")).ok());
        index.as_ref().is_some_and(|index| {
            dir.strip_prefix(&self.workdir)
                .is_ok_and(|rel| index.find_prefix(rel.join("")).is_ok())
        })
    }

    /// Says in `found` what `batch` changed, once the directories new in it are watched: what is
    /// put in one before then is seen by the refresh, and what is put in it after, by the watcher.
    fn handle(&mut self, batch: Batch, found: &Found) {
        let mut updates = batch.missed;
        let mut thread_updates = batch.missed;
        // What git ignores may have changed, or directories have been made unseen.
        let mut look_again = batch.missed;
        let mut new_dirs = vec![];

        for event in batch.events {
            let event = match event {
                Ok(event) => event,
                Err(e) => {
                    found.report(format!("File watcher error: {e}"));
                    continue;
                }
            };
            let renamed = matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));

            for path in event.paths {
                let is_dir = path.symlink_metadata().is_ok_and(|meta| meta.is_dir());
                if is_dir && (renamed || matches!(event.kind, EventKind::Create(_))) {
                    new_dirs.push(path.clone());
                // A directory is modified, as Windows says, when what is in it changes, as when a
                // lock file comes and goes; what changed is reported with its own path.
                } else if is_dir && matches!(event.kind, EventKind::Modify(_)) {
                    continue;
                }
                if self.git_dirs.is_listener(&path) {
                    log::info!("Listening agents changed: {:?} ({:?})", path, event.kind);
                    found.saw(&path);
                    thread_updates = true;
                    break;
                }
                // Commits to the database are looked for by `pending_thread_updates`.
                if self.git_dirs.is_delta(&path) {
                    // A listener may be in it already.
                    thread_updates |= is_dir;
                    continue;
                }
                look_again |= self.says_what_is_ignored(&path);
                let relevant = match self.git_dirs.is_relevant(&path) {
                    Some(relevant) => relevant,
                    None => match self.repo.status_should_ignore(&path) {
                        Ok(ignored) => !ignored,
                        Err(e) => {
                            found.report(format!(
                                "File watcher couldn't tell whether git ignores {}: {e}",
                                path.display()
                            ));
                            true
                        }
                    },
                };
                if relevant {
                    log::info!("File changed: {:?} ({:?})", path, event.kind);
                    found.saw(&path);
                    updates = true;
                    break;
                }
            }
        }

        if look_again || !new_dirs.is_empty() {
            match open(self.repo.path(), &self.workdir) {
                Ok(repo) => self.repo = repo,
                Err(e) => log::warn!("File watcher couldn't open the repository again: {e}"),
            }
            if let Err(e) = self.add_new(look_again, new_dirs) {
                found.report(format!("File watcher error: {e}"));
            }
        }
        if thread_updates {
            found.pending_thread_updates.store(true, Ordering::Relaxed);
        }
        if updates {
            found.pending_updates.store(true, Ordering::Relaxed);
        }
    }

    /// Watch `new_dirs`, or everything if `all`.
    fn add_new(&mut self, all: bool, mut new_dirs: Vec<PathBuf>) -> notify::Result<()> {
        if !adds_each_directory() {
            return Ok(());
        }
        if all {
            return self.add_all();
        }
        let index = OnceCell::new();
        new_dirs.retain(|dir| self.can_matter(dir, &index));
        self.add_trees(new_dirs)
    }

    /// Whether `path` is a file that says what git ignores.
    fn says_what_is_ignored(&self, path: &Path) -> bool {
        path.file_name().is_some_and(|name| name == ".gitignore")
            || path
                .strip_prefix(&self.git_dirs.common_dir)
                .is_ok_and(|rel| rel == Path::new("info/exclude"))
    }
}

/// Whether each directory is watched by itself, as by inotify, and so can be passed over, rather
/// than a whole tree at once.
fn adds_each_directory() -> bool {
    RecommendedWatcher::kind() == WatcherKind::Inotify
}

fn open(git_dir: &Path, workdir: &Path) -> Result<Repository, git2::Error> {
    let mut repo = Repository::open(git_dir)?;
    repo.set_workdir(workdir, false)?;
    Ok(repo)
}

fn watch_file(file: &Path, found: &Found, sender: EventSender, events: &Events) -> Res<()> {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let file_dir = file.parent().map(canonical);
    let file_target = file_dir
        .as_ref()
        .and_then(|d| file.file_name().map(|n| d.join(n)));

    let mut watcher = new_watcher(sender)?;
    if let Some(dir) = &file_dir {
        watcher
            .watch(dir, RecursiveMode::NonRecursive)
            .map_err(Error::FileWatcher)?;
    }
    found.watching.store(true, Ordering::Relaxed);

    while let Some(batch) = events.next() {
        let mut updates = batch.missed;
        for event in batch.events {
            match event {
                Ok(event) => {
                    for path in &event.paths {
                        if file_target.as_ref() == Some(path) && !path.is_dir() {
                            found.saw(path);
                            updates = true;
                        }
                    }
                }
                Err(e) => found.report(format!("File watcher error: {e}")),
            }
        }
        if updates {
            found.pending_updates.store(true, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// For a linked worktree, `git_dir` is `<common_dir>/worktrees/<name>`.
/// Otherwise the two are the same directory.
struct GitDirs {
    git_dir: PathBuf,
    common_dir: PathBuf,
}

impl GitDirs {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_that_do_not_fit_the_queue_are_said_to_be_missed() {
        let (sender, events) = event_queue();
        let change = || Ok(Event::new(EventKind::Modify(ModifyKind::Any)));
        for _ in 0..=MAX_QUEUED_EVENTS {
            sender.send(change());
        }
        let batch = events.next().unwrap();
        assert!(batch.missed);
        assert_eq!(batch.events.len(), MAX_QUEUED_EVENTS);

        sender.send(change());
        assert!(!events.next().unwrap().missed);

        for _ in 0..=MAX_QUEUED_EVENTS {
            sender.send(change());
        }
        sender.stop();
        assert!(events.next().is_none());
    }
}
