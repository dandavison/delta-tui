use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use stdext::function_name;

use crate::{file_watcher::FileWatcher, git};

use crate::{
    repo_setup_clone,
    tests::helpers::{RepoTestContext, run},
};

/// Starts a watcher on `workdir`, discards events from setup, runs `cmd` in
/// `workdir` and reports whether the watcher saw a change.
fn watcher_sees(workdir: &Path, cmd: &[&str]) -> bool {
    !watcher_sees_effect_of(workdir, || {
        run(workdir, cmd);
    })
    .is_empty()
}

/// The paths whose changes a watcher on `workdir` takes as reasons to refresh, once `action` has
/// run: none if it sees no change.
fn watcher_sees_effect_of(workdir: &Path, action: impl FnOnce()) -> Vec<PathBuf> {
    let watcher = started_watcher(workdir);
    action();
    next_update(&watcher)
}

/// A watcher on `workdir` that has started, with events from setup discarded.
fn started_watcher(workdir: &Path) -> FileWatcher {
    let watcher = FileWatcher::new(&git2::Repository::open(workdir).unwrap()).unwrap();
    // It starts watching on a thread of its own, which has taken over half a second.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !watcher.is_watching() {
        assert!(Instant::now() < deadline, "the watcher did not start");
        thread::sleep(Duration::from_millis(10));
    }
    // Events from setup can still arrive once it has started.
    thread::sleep(Duration::from_millis(500));
    watcher.pending_updates();
    watcher.take_seen();
    watcher
}

/// The paths whose changes `watcher` next takes as reasons to refresh: none if it sees no change.
fn next_update(watcher: &FileWatcher) -> Vec<PathBuf> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if watcher.pending_updates() {
            return watcher.take_seen();
        }
        thread::sleep(Duration::from_millis(50));
    }
    vec![]
}

#[test]
fn commit_in_main_checkout_triggers_refresh() {
    let ctx = repo_setup_clone!();
    fs::write(ctx.dir.join("initial-file"), "changed").unwrap();

    assert!(watcher_sees(&ctx.dir, &["git", "commit", "-am", "change"]));
}

/// Adds a linked worktree on a new branch next to `dir`. The path is relative
/// because on Windows `dir` has the `\\?\` prefix from `fs::canonicalize`,
/// which git cannot create directories under.
fn add_worktree(dir: &Path) {
    run(dir, &["git", "worktree", "add", "../worktree", "-b", "wt"]);
}

#[test]
fn commit_in_linked_worktree_triggers_refresh() {
    let ctx = repo_setup_clone!();
    let worktree = ctx.dir.parent().unwrap().join("worktree");
    add_worktree(&ctx.dir);
    fs::write(worktree.join("initial-file"), "changed").unwrap();

    assert!(watcher_sees(&worktree, &["git", "commit", "-am", "change"]));
}

#[test]
fn checkout_in_linked_worktree_triggers_refresh() {
    let ctx = repo_setup_clone!();
    let worktree = ctx.dir.parent().unwrap().join("worktree");
    add_worktree(&ctx.dir);
    run(&worktree, &["git", "branch", "other"]);

    assert!(watcher_sees(&worktree, &["git", "switch", "other"]));
}

#[test]
fn reading_status_does_not_trigger_refresh() {
    let ctx = repo_setup_clone!();
    // A tracked file whose mtime no longer matches the index makes `git status`
    // and `git diff` rewrite the index unless told not to.
    thread::sleep(Duration::from_millis(1100));
    run(&ctx.dir, &["touch", "initial-file"]);

    let seen = watcher_sees_effect_of(&ctx.dir, || {
        git::status(&ctx.dir).unwrap();
        git::diff_unstaged(&ctx.local_repo, None).unwrap();
        git::diff_staged(&ctx.local_repo, None).unwrap();
    });
    assert!(seen.is_empty(), "the watcher saw changes to {seen:?}");
}

/// Packages that link to each other, as pnpm's workspaces do, make a graph with exponentially many
/// paths through it. Following the links, the watcher never started, and kept every path.
#[cfg(unix)]
#[test]
fn packages_linked_to_each_other_are_watched_once() {
    let ctx = repo_setup_clone!();
    for package in 0..60 {
        let links = ctx.dir.join(format!("packages/{package}/links"));
        fs::create_dir_all(&links).unwrap();
        for linked in (0..package).rev().take(4) {
            let target = format!("../../{linked}");
            std::os::unix::fs::symlink(target, links.join(linked.to_string())).unwrap();
        }
    }
    let file = ctx.dir.join("packages/59/file");
    fs::write(&file, "tracked").unwrap();
    run(&ctx.dir, &["git", "add", "."]);

    let watcher = started_watcher(&ctx.dir);
    fs::write(&file, "changed").unwrap();
    assert_eq!(next_update(&watcher)[0], file);
}

#[test]
fn untracked_file_in_new_directory_triggers_refresh() {
    let ctx = repo_setup_clone!();
    let watcher = started_watcher(&ctx.dir);
    let dir = ctx.dir.join("new/nested");
    fs::create_dir_all(&dir).unwrap();
    assert!(!next_update(&watcher).is_empty());
    settle(&watcher);

    fs::write(dir.join("untracked"), "").unwrap();
    assert_eq!(next_update(&watcher)[0], dir.join("untracked"));
}

#[test]
fn file_in_directory_moved_into_the_repository_triggers_refresh() {
    let ctx = repo_setup_clone!();
    let outside = ctx.dir.parent().unwrap().join("outside");
    fs::create_dir_all(outside.join("nested")).unwrap();
    let watcher = started_watcher(&ctx.dir);
    let dir = ctx.dir.join("inside");
    fs::rename(outside, &dir).unwrap();
    assert!(!next_update(&watcher).is_empty());
    settle(&watcher);

    fs::write(dir.join("nested/untracked"), "").unwrap();
    assert_eq!(next_update(&watcher)[0], dir.join("nested/untracked"));
}

#[test]
fn directory_no_longer_ignored_is_watched() {
    let ctx = repo_setup_clone!();
    let ignored = ctx.dir.join("ignored/nested");
    fs::create_dir_all(&ignored).unwrap();
    fs::write(ctx.dir.join(".gitignore"), "ignored/\n").unwrap();
    let watcher = started_watcher(&ctx.dir);
    fs::write(ignored.join("file"), "").unwrap();
    assert_eq!(next_update(&watcher), Vec::<PathBuf>::new());

    fs::write(ctx.dir.join(".gitignore"), "").unwrap();
    assert!(!next_update(&watcher).is_empty());
    settle(&watcher);

    fs::write(ignored.join("file"), "changed").unwrap();
    assert_eq!(next_update(&watcher)[0], ignored.join("file"));
}

#[test]
fn tracked_file_in_ignored_directory_triggers_refresh() {
    let ctx = repo_setup_clone!();
    fs::create_dir(ctx.dir.join(".vscode")).unwrap();
    let file = ctx.dir.join(".vscode/settings.json");
    fs::write(&file, "{}").unwrap();
    let ignore = ".vscode/\n!.vscode/*.json\n";
    fs::write(ctx.dir.join(".gitignore"), ignore).unwrap();
    run(&ctx.dir, &["git", "add", "-f", ".vscode/settings.json"]);

    let seen = watcher_sees_effect_of(&ctx.dir, || fs::write(&file, "[]").unwrap());
    assert_eq!(seen[0], file);
}

/// Discards the rest of the events of a change already seen.
fn settle(watcher: &FileWatcher) {
    thread::sleep(Duration::from_millis(500));
    watcher.pending_updates();
    watcher.take_seen();
}
