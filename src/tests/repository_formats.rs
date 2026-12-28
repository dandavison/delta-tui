//! Repositories in the formats `git init` can make other than the default: reftable ref
//! storage and SHA-256 object names.

use super::*;

/// Make the test's clone and its remote again, with `git init <init_args>`: a remote with one
/// commit, and a clone one commit ahead of it with a change not staged.
fn reinit(ctx: &TestContext, init_args: &[&str]) {
    fs::remove_dir_all(ctx.dir.join(".git")).unwrap();
    fs::remove_file(ctx.dir.join("initial-file")).unwrap();
    fs::remove_dir_all(&ctx.remote_dir).unwrap();
    fs::create_dir_all(&ctx.remote_dir).unwrap();

    let init = |dir: &std::path::Path, bare: &[&str]| {
        let mut cmd = vec!["git", "init", "--initial-branch=main"];
        cmd.extend(bare);
        cmd.extend(init_args);
        run(dir, &cmd);
    };
    init(&ctx.remote_dir, &["--bare"]);
    init(&ctx.dir, &[]);
    commit(&ctx.dir, "initial-file", "hello");
    run(&ctx.dir, &["git", "remote", "add", "origin", "../remote"]);
    run(&ctx.dir, &["git", "push", "-u", "origin", "main"]);
    commit(&ctx.dir, "firstfile", "testing\n");
    fs::write(ctx.dir.join("firstfile"), "changed\n").unwrap();
}

fn assert_shows_status(ctx: &mut TestContext) {
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(""));

    let screen = ctx.redact_buffer();
    for expected in [
        "Branch: main",
        "Your branch is ahead of 'origin/main' by 1 commit(s).",
        "Unstaged changes (1)",
        "firstfile | 2 +-",
        "main add firstfile",
        "origin/main add initial-file",
    ] {
        assert!(screen.contains(expected), "{expected}\n{screen}");
    }
}

#[test]
fn status_in_a_reftable_repository() {
    let mut ctx = setup_clone!();
    reinit(&ctx, &["--ref-format=reftable"]);
    assert_shows_status(&mut ctx);
}

#[test]
fn status_in_a_sha256_repository() {
    let mut ctx = setup_clone!();
    reinit(&ctx, &["--object-format=sha256"]);
    assert_shows_status(&mut ctx);
}

/// A comment on a line of a commit quotes the line, as it does in a SHA-1 repository.
#[test]
fn a_comment_on_a_commits_line_in_a_sha256_repository_quotes_the_line() {
    let mut ctx = setup_clone!();
    reinit(&ctx, &["--object-format=sha256"]);
    let mut app = ctx.init_app_as_pager_of(&["git", "log", "-p"]);
    ctx.update(&mut app, keys("/testing<enter>iline note<ctrl+s>"));

    let shown = super::local_pr::review_cli(&ctx.dir, &["show", "--workspace"]);
    assert!(shown.contains("> testing"), "{shown}");
}
