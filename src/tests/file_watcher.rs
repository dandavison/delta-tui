use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use stdext::function_name;

use crate::{
    file_watcher::{FileWatcher, GitDirs, Tree},
    git,
};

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
fn watcher_sees_effect_of(workdir: &Path, action: impl FnOnce()) -> Vec<std::path::PathBuf> {
    refresh_after(workdir, action).unwrap_or_default()
}

/// What a watcher on `workdir` saw when it said to refresh, once `action` has run, or `None` if it
/// did not.
fn refresh_after(workdir: &Path, action: impl FnOnce()) -> Option<Vec<std::path::PathBuf>> {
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

    action();

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if watcher.pending_updates() {
            return Some(watcher.take_seen());
        }
        thread::sleep(Duration::from_millis(50));
    }
    None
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

/// Packages that link to each other, as pnpm workspaces link them
/// (`m<i>/node_modules/m<j> -> ../../m<j>`), make exponentially many paths through the links. A
/// watcher that follows them never finishes starting.
#[cfg(unix)]
#[test]
fn linked_packages_do_not_stop_the_watcher_starting() {
    let ctx = repo_setup_clone!();
    fs::write(ctx.dir.join(".gitignore"), "node_modules/\n").unwrap();
    let n: usize = 40;
    for i in 0..n {
        fs::create_dir_all(ctx.dir.join(format!("m{i}/node_modules"))).unwrap();
        for j in i.saturating_sub(4)..i {
            std::os::unix::fs::symlink(
                format!("../../m{j}"),
                ctx.dir.join(format!("m{i}/node_modules/m{j}")),
            )
            .unwrap();
        }
    }

    assert!(watcher_sees(&ctx.dir, &["touch", "m0/new-file"]));
}

#[test]
fn directories_git_ignores_are_not_watched() {
    let ctx = repo_setup_clone!();
    for dir in [
        "src/nested",
        "src/node_modules/a",
        "node_modules/a",
        ".vscode",
    ] {
        fs::create_dir_all(ctx.dir.join(dir)).unwrap();
    }
    fs::write(
        ctx.dir.join(".gitignore"),
        "node_modules/\n.vscode/\n!.vscode/tracked\n",
    )
    .unwrap();
    fs::write(ctx.dir.join(".vscode/tracked"), "").unwrap();
    run(&ctx.dir, &["git", "add", "-f", ".vscode/tracked"]);

    let git_dir = ctx.dir.join(".git");
    let tree = Tree {
        workdir: ctx.dir.clone(),
        git_dirs: GitDirs {
            git_dir: git_dir.clone(),
            common_dir: git_dir.clone(),
        },
    };
    let mut watched = vec![];
    tree.watch(vec![ctx.dir.clone()], &mut |dir| {
        watched.push(dir.to_path_buf());
        Ok(())
    })
    .unwrap();

    assert!(watched.contains(&git_dir.join("refs/heads")));
    assert!(!watched.contains(&git_dir.join("objects")));
    watched.retain(|dir| !dir.starts_with(&git_dir));
    watched.sort();
    let expected = ["", ".vscode", "src", "src/nested"].map(|dir| match dir {
        "" => ctx.dir.clone(),
        dir => ctx.dir.join(dir),
    });
    assert_eq!(watched, expected);
}

#[test]
fn making_an_ignored_directory_does_not_trigger_refresh() {
    let ctx = repo_setup_clone!();
    fs::write(ctx.dir.join(".gitignore"), "ignored/\n").unwrap();
    let seen = refresh_after(&ctx.dir, || {
        fs::create_dir_all(ctx.dir.join("ignored/nested")).unwrap();
    });
    assert_eq!(seen, None);
}

/// Writes `file` once the watcher has had time to watch the directory it is in, and gives the
/// watcher time to see it.
fn write_later(file: &Path) {
    thread::sleep(Duration::from_millis(500));
    fs::write(file, "").unwrap();
    thread::sleep(Duration::from_millis(500));
}

#[test]
fn file_in_new_directory_triggers_refresh() {
    let ctx = repo_setup_clone!();
    let file = ctx.dir.join("new/nested/file");
    let seen = watcher_sees_effect_of(&ctx.dir, || {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        write_later(&file);
    });
    assert!(seen.contains(&file), "the watcher saw changes to {seen:?}");
}

#[test]
fn file_in_directory_moved_into_the_repository_triggers_refresh() {
    let ctx = repo_setup_clone!();
    let outside = ctx.dir.parent().unwrap().join("outside");
    fs::create_dir_all(outside.join("nested")).unwrap();
    let file = ctx.dir.join("inside/nested/file");
    let seen = watcher_sees_effect_of(&ctx.dir, || {
        fs::rename(&outside, ctx.dir.join("inside")).unwrap();
        write_later(&file);
    });
    assert!(seen.contains(&file), "the watcher saw changes to {seen:?}");
}

#[test]
fn file_in_directory_no_longer_ignored_triggers_refresh() {
    let ctx = repo_setup_clone!();
    let file = ctx.dir.join("ignored/nested/file");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(ctx.dir.join(".gitignore"), "ignored/\n").unwrap();
    let seen = watcher_sees_effect_of(&ctx.dir, || {
        fs::write(ctx.dir.join(".gitignore"), "").unwrap();
        write_later(&file);
    });
    assert!(seen.contains(&file), "the watcher saw changes to {seen:?}");
}
